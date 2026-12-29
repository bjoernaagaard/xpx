use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, anyhow};
use ruff_db::Db as SourceDb;
use ruff_db::diagnostic::Diagnostic as TyDiagnostic;
use ruff_db::files::{File, FileRootKind, Files, system_path_to_file};
use ruff_db::parsed::{ParsedModuleGuard, ParsedModuleRef, parsed_module};
use ruff_db::source::{SourceText, source_text};
use ruff_db::system::{OsSystem, System, SystemPath, SystemPathBuf};
use ruff_db::vendored::VendoredFileSystem;
use ruff_diagnostics::SourceMap;
use ruff_python_ast::PythonVersion;
use ruff_source_file::LineIndex;
use rustc_hash::FxHashSet;
use salsa::Setter;
use ty_module_resolver::{Db as ModuleResolverDb, FallibleStrategy, SearchPathSettings};
use ty_python_core::platform::PythonPlatform;
use ty_python_core::program::ProgramSettings;
use ty_python_core::{Db as PythonCoreDb, Program, ProgramFile};
use ty_python_semantic::dependency::DependencyMetadata;
use ty_python_semantic::lint::{LintRegistry, RuleSelection};
use ty_python_semantic::{
    AnalysisSettings, Db as SemanticDb, ProgramEnvironment, PythonEnvironment, PythonVersionSource,
    PythonVersionWithSource, ReturnTypeInference, SysPrefixPathOrigin, default_lint_registry,
};

use crate::types::overlay::OverlaySystem;
use crate::types::stubs::{PROBES_FILE_NAME, select_conditional_stub_libraries, virtual_stub_root};
use crate::{FileIoError, SyntaxDiagnostic, write_file_if_unchanged};

/// How `XpxDb` locates a Python environment and its `site-packages`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EnvironmentMode {
    /// Discover the active virtualenv, Conda environment, project `.venv`, or `PATH` interpreter.
    #[default]
    AutoDiscover,
    /// Use an explicit Python interpreter or environment prefix path.
    Explicit(PathBuf),
    /// Ignore all ambient environments and rely strictly on vendored typeshed + conditional stubs.
    OfflineHermetic,
}

/// Configuration for building an [`XpxDb`].
#[derive(Debug, Clone)]
pub struct TyConfig {
    pub environment: EnvironmentMode,
    pub python_version: Option<PythonVersion>,
    pub project_root: Option<PathBuf>,
    pub src_roots: Vec<PathBuf>,
    pub extra_paths: Vec<PathBuf>,
    pub enable_bundled_stubs: bool,
    pub disable_eviction: bool,
}

impl Default for TyConfig {
    fn default() -> Self {
        Self {
            environment: EnvironmentMode::AutoDiscover,
            python_version: None,
            project_root: None,
            src_roots: Vec::new(),
            extra_paths: Vec::new(),
            enable_bundled_stubs: true,
            disable_eviction: true,
        }
    }
}

/// Deterministic, proximity-ordered `src_roots` derivation from project markers
/// (`pyproject.toml` / `.git`, plus `src/` layout), explicit project root, and nearest
/// non-package parent for standalone scripts. Skips nonexistent targets cleanly.
pub fn derive_src_roots(project_root: Option<&Path>, targets: &[PathBuf]) -> Vec<SystemPathBuf> {
    let Ok(cwd) = std::env::current_dir() else {
        return Vec::new();
    };
    let Ok(cwd_sys) = SystemPathBuf::from_path_buf(cwd) else {
        return Vec::new();
    };
    if !cwd_sys.is_absolute() {
        return Vec::new();
    }
    let os = OsSystem::new(&cwd_sys);

    roots_for_system(&os, project_root, targets)
}

pub(super) fn roots_for_system(
    os: &dyn System,
    project_root: Option<&Path>,
    targets: &[PathBuf],
) -> Vec<SystemPathBuf> {
    let mut seen: FxHashSet<SystemPathBuf> = FxHashSet::default();
    let mut roots: Vec<SystemPathBuf> = Vec::new();
    let mut push_unique = |sys: SystemPathBuf| {
        if os.is_directory(&sys) && seen.insert(sys.clone()) {
            roots.push(sys);
        }
    };

    if let Some(root) = project_root
        && let Ok(sys) = canonical_existing_system_path(root, os)
    {
        let src_dir = sys.join("src");
        if os.is_directory(&src_dir) {
            push_unique(src_dir);
        }
        // ty resolves sibling imports relative to each importing file below a first-party
        // root. Making every parent global would let a/utils.py shadow b/utils.py.
        push_unique(sys);
        return roots;
    }
    for target in targets {
        let Ok(abs_sys) = canonical_existing_system_path(target, os) else {
            continue;
        };
        let dir = if os.is_file(&abs_sys) {
            abs_sys.parent().unwrap_or(&abs_sys).to_path_buf()
        } else {
            abs_sys
        };

        let non_pkg_root = nearest_non_package_parent(os, &dir);
        push_unique(non_pkg_root);

        if let Some(marker_root) = find_project_marker_ancestor(os, &dir) {
            let src_dir = marker_root.join("src");
            if os.is_directory(&src_dir) {
                push_unique(src_dir);
            }
            push_unique(marker_root);
        }
    }

    if roots.is_empty() {
        let cwd_sys = os.current_directory().to_path_buf();
        let canon_cwd = os.canonicalize_path(&cwd_sys).unwrap_or(cwd_sys);
        if os.is_directory(&canon_cwd) {
            roots.push(canon_cwd);
        }
    }

    roots
}

fn absolute_preserving_symlinks(path: &Path, cwd: &SystemPath) -> Result<SystemPathBuf> {
    let raw = SystemPathBuf::from_path_buf(path.to_path_buf())
        .map_err(|p| anyhow!("non-UTF-8 path: {}", p.display()))?;
    Ok(SystemPath::absolute(&raw, cwd))
}

/// Strictly canonicalizes an existing path through `OsSystem::canonicalize_path` (strips Windows
/// `\\?\` verbatim prefixes via `dunce` and resolves symlinks + `..` per OS semantics). Fails
/// closed if the path does not exist, preventing `missing/../existing.py` lexical redirection.
pub(super) fn canonical_existing_system_path(
    path: &Path,
    system: &dyn System,
) -> Result<SystemPathBuf> {
    let raw = SystemPathBuf::from_path_buf(path.to_path_buf())
        .map_err(|p| anyhow!("non-UTF-8 path: {}", p.display()))?;
    let os_path = if raw.is_absolute() {
        raw
    } else {
        system.current_directory().join(&raw)
    };
    system
        .canonicalize_path(&os_path)
        .with_context(|| format!("failed to canonicalize path `{}`", path.display()))
}

pub(super) fn canonical_or_absolute_path(
    path: &Path,
    system: &dyn System,
) -> Result<SystemPathBuf> {
    let raw = SystemPathBuf::from_path_buf(path.to_path_buf())
        .map_err(|p| anyhow!("non-UTF-8 path: {}", p.display()))?;
    let os_path = if raw.is_absolute() {
        raw
    } else {
        system.current_directory().join(&raw)
    };
    match system.canonicalize_path(&os_path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SystemPath::absolute(
            os_path.simplified(),
            system.current_directory(),
        )),
        Err(error) => Err(error.into()),
    }
}

fn find_project_marker_ancestor(system: &dyn System, start: &SystemPath) -> Option<SystemPathBuf> {
    for ancestor in start.ancestors() {
        if system.is_file(&ancestor.join("pyproject.toml"))
            || system.path_exists(&ancestor.join(".git"))
        {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

pub(super) fn nearest_non_package_parent(system: &dyn System, start: &SystemPath) -> SystemPathBuf {
    let mut current = start;
    while system.is_file(&current.join("__init__.py"))
        || system.is_file(&current.join("__init__.pyi"))
    {
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }
    current.to_path_buf()
}

/// Internal Salsa trait allowing `Program::from_settings`, probe resolution, and shadowed-library
/// checks to be cached in tracked queries.
#[salsa::db]
pub(super) trait XpxProgramDb: SemanticDb {
    fn xpx_program_settings(&self) -> &ProgramSettings;
    fn xpx_probes_file(&self) -> Option<File>;
    fn xpx_extra_paths(&self) -> &[SystemPathBuf];
}

#[salsa::tracked(returns(copy))]
pub(super) fn cached_program(db: &dyn XpxProgramDb) -> Program<'_> {
    Program::from_settings(db, db.xpx_program_settings())
}

/// Lean Salsa `0.29` database backing `ty_python_semantic` inside `xpx`.
///
/// Cheaply `Clone`able across Rayon worker threads (`Send`, not `Sync`); shares `Arc<Files>`,
/// `OverlaySystem`, `VendoredFileSystem`, and `Arc<ProgramSettings>`.
#[salsa::db]
#[derive(Clone)]
pub struct XpxDb {
    storage: salsa::Storage<Self>,
    files: Arc<Files>,
    system: OverlaySystem,
    vendored: VendoredFileSystem,
    program_settings: Arc<ProgramSettings>,
    analysis_settings: Arc<AnalysisSettings>,
    rule_selection: Arc<RuleSelection>,
    project_root: SystemPathBuf,
    extra_paths: Arc<Vec<SystemPathBuf>>,
    mounted_stub_libraries: Arc<BTreeSet<&'static str>>,
    probes_file: Arc<OnceLock<Option<File>>>,
}

impl XpxDb {
    /// Constructs a configured [`XpxDb`], registering search roots before interning `Program`.
    pub fn new(config: &TyConfig) -> Result<Self> {
        let cwd = std::env::current_dir().context("failed to read current working directory")?;
        let cwd_sys = SystemPathBuf::from_path_buf(cwd)
            .map_err(|p| anyhow!("non-UTF-8 current directory: {}", p.display()))?;
        let os = OsSystem::new(&cwd_sys);

        Self::with_system(
            config,
            OverlaySystem::new(
                os,
                virtual_stub_root().to_path_buf(),
                &BTreeSet::new(),
                false,
            ),
        )
    }

    pub(super) fn with_system(config: &TyConfig, mut system: OverlaySystem) -> Result<Self> {
        #[cfg(test)]
        super::engine::DBS.set(super::engine::DBS.get() + 1);
        let os = &system;
        let cwd_sys = os.current_directory().to_path_buf();
        let project_root = match &config.project_root {
            Some(root) => canonical_or_absolute_path(root, os)?,
            None => os.canonicalize_path(&cwd_sys).unwrap_or(cwd_sys),
        };

        let src_roots = resolve_system_paths(&config.src_roots, os, &project_root)?;
        let extra_paths = resolve_optional_paths(&config.extra_paths, os)?;

        let (python_environment, env_site_packages, real_stdlib_path, discovered_version) =
            match resolve_environment(&config.environment, &project_root, system.os()) {
                Ok(resolved) => resolved,
                // Treat a stale ambient virtualenv like an absent interpreter. Project
                // modules, vendored typeshed and conditional stubs are still available.
                Err(_) if config.environment == EnvironmentMode::AutoDiscover => {
                    (None, Vec::new(), None, None)
                }
                Err(error) => return Err(error),
            };
        if system.snapshot.is_some() {
            system.environment_roots = env_site_packages
                .iter()
                .chain(&real_stdlib_path)
                .flat_map(|root| {
                    std::iter::once(root.clone()).chain(system.os().canonicalize_path(root).ok())
                })
                .collect();
        }

        let mounted_stub_libraries = if config.enable_bundled_stubs {
            select_conditional_stub_libraries(&system, &src_roots, &extra_paths, &env_site_packages)
        } else {
            BTreeSet::new()
        };

        let virtual_root = virtual_stub_root().to_path_buf();
        system.mount_stubs(&mounted_stub_libraries);

        let mut site_packages_paths = env_site_packages;
        // Virtual fallback root ALWAYS goes last in site_packages_paths.
        site_packages_paths.push(virtual_root);

        let vendored = ty_vendored::file_system().clone();
        let search_settings = SearchPathSettings {
            extra_paths: extra_paths.clone(),
            src_roots,
            custom_typeshed: None,
            site_packages_paths,
            real_stdlib_path,
        };
        let search_paths = search_settings
            .to_search_paths(&system, &vendored, &FallibleStrategy)
            .map_err(|err| anyhow!("failed to build ty search paths: {err}"))?;

        let python_version = resolve_python_version(config.python_version, discovered_version);
        let program_settings = ProgramSettings {
            python_version,
            python_platform: PythonPlatform::default(),
            search_paths,
            python_environment: Ok(python_environment),
        };

        let analysis_settings = AnalysisSettings {
            return_type_inference: ReturnTypeInference::Always,
            ..AnalysisSettings::default()
        };
        let rule_selection = RuleSelection::from_registry(default_lint_registry());

        let mut db = Self {
            #[cfg(not(test))]
            storage: salsa::Storage::default(),
            #[cfg(test)]
            storage: super::engine::tests::storage(),
            files: Arc::default(),
            system,
            vendored,
            program_settings: Arc::new(program_settings),
            analysis_settings: Arc::new(analysis_settings),
            rule_selection: Arc::new(rule_selection),
            project_root,
            extra_paths: Arc::new(extra_paths),
            mounted_stub_libraries: Arc::new(mounted_stub_libraries),
            probes_file: Arc::new(OnceLock::new()),
        };

        db.program_settings
            .search_paths
            .try_register_static_roots(&db);

        if config.disable_eviction {
            ruff_db::disable_eviction(&mut db);
        }

        // Prime cached Program before cloning across workers.
        let _ = db.program();
        Ok(db)
    }

    pub(super) fn buffer_path(&self) -> Option<&Path> {
        self.system
            .buffer
            .as_deref()
            .map(|(key, _)| key.as_std_path())
    }

    /// The edit loop owns its private database, so no worker can observe a candidate.
    pub(super) fn update_buffer(&mut self, text: &str, map: &SourceMap) -> Result<(), FileIoError> {
        let path = self
            .buffer_path()
            .expect("edit sessions always open a buffer");
        let file = self.open_target_file(path)?;
        let updated = source_text(self, file).with_text(text.to_owned(), map);
        file.set_source_text_override(self).to(Some(updated));
        Ok(())
    }

    pub(super) fn snapshot_error(&self) -> Option<&String> {
        self.system.snapshot.as_ref()?.error.get()
    }

    /// Returns the Salsa-cached [`Program`].
    pub fn program(&self) -> Program<'_> {
        cached_program(self)
    }

    /// Returns the [`ProgramEnvironment`] for this database's program.
    pub fn program_environment(&self) -> ProgramEnvironment<'_> {
        ProgramEnvironment::from_program(self.program())
    }

    /// Returns the set of bundled fallback libraries mounted in this database.
    pub fn mounted_stub_libraries(&self) -> &BTreeSet<&'static str> {
        &self.mounted_stub_libraries
    }

    /// Returns the virtual stub root mounted by this database's [`OverlaySystem`].
    pub fn virtual_stub_root(&self) -> &SystemPath {
        self.system.virtual_root()
    }

    /// Returns configured `extra_paths` (canonicalized).
    pub fn extra_paths(&self) -> &[SystemPathBuf] {
        &self.extra_paths
    }

    /// Returns the Salsa [`File`] for the internal `_xpx_probes.pyi` module.
    pub fn probes_file(&self) -> Option<File> {
        *self.probes_file.get_or_init(|| {
            let probe_path = self.system.virtual_root().join(PROBES_FILE_NAME);
            system_path_to_file(self, &probe_path).ok()
        })
    }

    /// Pre-registers all explicit target paths that reside inside a `SitePackages` root under
    /// `FileRootKind::Project` BEFORE parallel checking begins, ensuring another worker cannot
    /// import and parse a target first with `TokenRetention::Defer`.
    pub fn register_explicit_targets(&self, paths: &[PathBuf]) {
        for path in paths {
            if let Ok(sys_path) = canonical_existing_system_path(path, &self.system) {
                self.promote_site_packages_target(&sys_path);
            }
        }
    }

    pub(super) fn promote_explicit_targets(&self, paths: &[SystemPathBuf]) {
        for sys_path in paths {
            self.promote_site_packages_target(sys_path);
        }
    }

    fn promote_site_packages_target(&self, sys_path: &SystemPath) {
        if self
            .files
            .root(self, sys_path)
            .is_some_and(|root| root.kind_at_time_of_creation(self) == FileRootKind::SitePackages)
        {
            self.files
                .try_add_root(self, sys_path, FileRootKind::Project);
        }
    }

    /// Resolves an existing filesystem path to its canonical [`SystemPathBuf`] via `OverlaySystem`
    /// (fails closed if canonicalization fails so `missing/../existing.py` cannot redirect to
    /// `existing.py`) and returns `(File, canonical_path)`.
    pub fn open_target_file_with_path(
        &self,
        path: &Path,
    ) -> Result<(File, SystemPathBuf), FileIoError> {
        let sys_path =
            canonical_existing_system_path(path, &self.system).map_err(|err| FileIoError {
                path: path.to_path_buf(),
                message: err.to_string(),
            })?;
        self.promote_site_packages_target(&sys_path);

        let file = system_path_to_file(self, &sys_path).map_err(|err| FileIoError {
            path: path.to_path_buf(),
            message: format!("failed to open file: {err:?}"),
        })?;
        Ok((file, sys_path))
    }

    /// Resolves a filesystem path into a Salsa [`File`].
    pub fn open_target_file(&self, path: &Path) -> Result<File, FileIoError> {
        self.open_target_file_with_path(path).map(|(file, _)| file)
    }

    /// Reads source text and parses a target file once via `ruff_db`.
    ///
    /// Enforces `source.read_error()` and `parsed.errors()` before returning the single-parse AST.
    pub fn load_target_file(
        &self,
        path: &Path,
        clear_on_drop: bool,
    ) -> std::result::Result<LoadedTargetFile<'_>, TargetLoadError> {
        let file = self.open_target_file(path).map_err(TargetLoadError::Io)?;
        self.load_opened_file(file, path, clear_on_drop)
    }

    /// Loads an already-opened [`File`] via `ruff_db::source::source_text` and
    /// `ruff_db::parsed::parsed_module`, checking both read errors and syntax errors.
    pub fn load_opened_file(
        &self,
        file: File,
        display_path: &Path,
        clear_on_drop: bool,
    ) -> std::result::Result<LoadedTargetFile<'_>, TargetLoadError> {
        let source = source_text(self, file);
        if let Some(read_err) = source.read_error() {
            return Err(TargetLoadError::Io(FileIoError {
                path: display_path.to_path_buf(),
                message: read_err.to_string(),
            }));
        }

        let program_file = self.program_file(file);
        let parsed_module_handle = parsed_module(self, program_file.python_file(self));
        let parsed = if clear_on_drop {
            ParsedHandle::Guarded(parsed_module_handle.load_then_clear_on_drop(self))
        } else {
            ParsedHandle::Retained(parsed_module_handle.load(self))
        };

        if let Some(first_err) = parsed.as_ref().errors().first() {
            let locator = LineIndex::from_source_text(source.as_str());
            let range = source.as_notebook().map_or(first_err.location, |nb| {
                crate::notebook::NotebookMap::new(nb).clamp_to_cell(first_err.location)
            });
            let location = locator.line_column(range.start(), source.as_str());
            return Err(TargetLoadError::Syntax(SyntaxDiagnostic {
                path: display_path.to_path_buf(),
                location,
                message: first_err.error.to_string(),
            }));
        }

        Ok(LoadedTargetFile {
            file,
            program_file,
            source,
            parsed,
        })
    }

    /// Updates a file's in-memory text in Salsa via `set_source_text_override` (requires exclusive
    /// `&mut self`, i.e., after all worker `XpxDb` clones have dropped).
    ///
    /// Rejects `.ipynb` files so notebooks are preserved byte-for-byte under `--fix`.
    pub fn stage_source_override(
        &mut self,
        file: File,
        candidate_text: String,
    ) -> Result<SourceText> {
        let current_source = source_text(self, file);
        if current_source.is_notebook() || is_ipynb_path(file.path(self).as_str()) {
            anyhow::bail!("autofix is not supported for Jupyter notebooks (.ipynb)");
        }
        let next_source = current_source.with_text(candidate_text, &SourceMap::default());
        file.set_source_text_override(self)
            .to(Some(next_source.clone()));
        Ok(next_source)
    }

    /// Clears a previously staged source override so the file reverts to its on-disk content.
    pub fn clear_source_override(&mut self, file: File) {
        file.set_source_text_override(self).to(None);
    }
}

/// Checks whether a file path refers to a Jupyter notebook (`.ipynb`).
pub fn is_ipynb_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
}

/// Builds a Rayon thread pool with `ruff_db::STACK_SIZE` (16 MiB) stacks for deep AST / `ty` walks.
pub fn build_ty_rayon_pool(num_threads: usize) -> Result<rayon::ThreadPool> {
    let mut builder = rayon::ThreadPoolBuilder::new().stack_size(ruff_db::STACK_SIZE);
    if num_threads > 0 {
        builder = builder.num_threads(num_threads);
    }
    builder
        .build()
        .context("failed to build Rayon pool with ruff_db::STACK_SIZE")
}

/// Result of failing to load a target file via `ruff_db`.
#[derive(Debug, Clone)]
pub enum TargetLoadError {
    Io(FileIoError),
    Syntax(SyntaxDiagnostic),
}

/// Holds either a guarded (auto-cleared on drop) or retained [`ParsedModuleRef`].
pub enum ParsedHandle {
    Guarded(ParsedModuleGuard),
    Retained(ParsedModuleRef),
}

impl AsRef<ParsedModuleRef> for ParsedHandle {
    fn as_ref(&self) -> &ParsedModuleRef {
        match self {
            Self::Guarded(guard) => guard,
            Self::Retained(parsed) => parsed,
        }
    }
}

/// A validated, single-parsed target file ready for `Checker` and lazy `TyTypeProvider`.
pub struct LoadedTargetFile<'db> {
    pub file: File,
    pub program_file: ProgramFile<'db>,
    pub source: SourceText,
    pub parsed: ParsedHandle,
}

impl LoadedTargetFile<'_> {
    pub fn parsed(&self) -> &ParsedModuleRef {
        self.parsed.as_ref()
    }
}

/// Applies validated iterative edits on a single file using `file.set_source_text_override`,
/// rejecting `.ipynb` files, writing to the exact canonical path opened by Salsa, reverting
/// overrides on syntax or write failure, and syncing the persisted file afterwards.
pub fn apply_fix_loop_with_db<F>(
    db: &mut XpxDb,
    path: &Path,
    max_iterations: usize,
    mut propose_next_source: F,
) -> Result<FixLoopOutcome>
where
    F: FnMut(&XpxDb, &LoadedTargetFile<'_>) -> Option<String>,
{
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
    {
        return Ok(FixLoopOutcome::RejectedNotebook);
    }

    let (file, canonical_path) = db
        .open_target_file_with_path(path)
        .map_err(|err| anyhow!("{}: {}", err.path.display(), err.message))?;

    if is_ipynb_path(canonical_path.as_str()) {
        return Ok(FixLoopOutcome::RejectedNotebook);
    }

    // Sync Salsa with live disk state BEFORE capturing revision & initial source so both come
    // from the exact same Salsa snapshot (no window for a stale cache to clobber an external edit).
    db.clear_source_override(file);
    file.sync(db);

    let initial_revision = file.revision(db);
    let initial_source = source_text(db, file);
    if initial_source.is_notebook() {
        return Ok(FixLoopOutcome::RejectedNotebook);
    }
    if let Some(read_err) = initial_source.read_error() {
        return Err(anyhow!("{}: {read_err}", path.display()));
    }

    let mut current_source_obj = initial_source;
    let mut iterations_applied = 0usize;
    let mut rolled_back = false;

    for _ in 0..max_iterations {
        let proposal = {
            let loaded = match db.load_opened_file(file, path, false) {
                Ok(loaded) => loaded,
                Err(TargetLoadError::Syntax(_)) => {
                    return Ok(FixLoopOutcome::SkippedSyntaxError);
                }
                Err(TargetLoadError::Io(err)) => {
                    return Err(anyhow!("{}: {}", err.path.display(), err.message));
                }
            };
            propose_next_source(db, &loaded)
        };

        let Some(candidate) = proposal else {
            break;
        };
        if candidate == current_source_obj.as_str() {
            break;
        }

        let staged = db.stage_source_override(file, candidate)?;
        let valid = db.load_opened_file(file, path, false).is_ok();
        if !valid {
            if iterations_applied == 0 {
                db.clear_source_override(file);
            } else {
                file.set_source_text_override(db)
                    .to(Some(current_source_obj.clone()));
            }
            rolled_back = true;
            break;
        }

        current_source_obj = staged;
        iterations_applied += 1;
    }

    if iterations_applied > 0 {
        let current_revision = match db.system().path_metadata(&canonical_path) {
            Ok(meta) => meta.revision(),
            Err(err) => {
                db.clear_source_override(file);
                file.sync(db);
                return Err(err).with_context(|| {
                    format!("failed to stat file before write: {canonical_path}")
                });
            }
        };
        if current_revision != initial_revision {
            db.clear_source_override(file);
            file.sync(db);
            anyhow::bail!("refusing to overwrite externally modified file {canonical_path}");
        }
        if let Err(err) = write_file_if_unchanged(
            canonical_path.as_std_path(),
            current_source_obj.as_str(),
            None,
            None,
        ) {
            db.clear_source_override(file);
            file.sync(db);
            return Err(err)
                .with_context(|| format!("failed to write fixed file {canonical_path}"));
        }
        // Clear in-memory override and sync so Salsa tracks the persisted disk revision.
        db.clear_source_override(file);
        file.sync(db);
    }

    Ok(FixLoopOutcome::Completed {
        iterations_applied,
        rolled_back,
        final_source: current_source_obj.as_str().to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixLoopOutcome {
    RejectedNotebook,
    SkippedSyntaxError,
    Completed {
        iterations_applied: usize,
        rolled_back: bool,
        final_source: String,
    },
}

#[salsa::db]
impl salsa::Database for XpxDb {}

#[salsa::db]
impl SourceDb for XpxDb {
    fn vendored(&self) -> &VendoredFileSystem {
        &self.vendored
    }

    fn system(&self) -> &dyn System {
        &self.system
    }

    fn files(&self) -> &Files {
        &self.files
    }
}

#[salsa::db]
impl ModuleResolverDb for XpxDb {}

#[salsa::db]
impl PythonCoreDb for XpxDb {
    fn should_check_file(&self, file: File) -> bool {
        !file.path(self).is_vendored_path()
    }
}

#[salsa::db]
impl SemanticDb for XpxDb {
    fn check_file(&self, file: File) -> Vec<TyDiagnostic> {
        ty_python_semantic::check_file_unwrap(self, self.program_file(file))
    }

    fn program_file(&self, file: File) -> ProgramFile<'_> {
        self.program().program_file(self, file)
    }

    fn project_root(&self, _file: File) -> &SystemPath {
        &self.project_root
    }

    fn python_version_with_source(&self, _file: File) -> &PythonVersionWithSource {
        &self.program_settings.python_version
    }

    fn rule_selection(&self, _file: File) -> &RuleSelection {
        &self.rule_selection
    }

    fn lint_registry(&self) -> &LintRegistry {
        default_lint_registry()
    }

    fn analysis_settings(&self, _file: File) -> &AnalysisSettings {
        &self.analysis_settings
    }

    fn dependency_metadata(&self, _file: File) -> Option<&DependencyMetadata> {
        None
    }

    fn verbose(&self) -> bool {
        false
    }

    fn is_open_file(&self, _file: File) -> bool {
        false
    }

    fn dyn_clone(&self) -> Box<dyn SemanticDb> {
        Box::new(self.clone())
    }
}

#[salsa::db]
impl XpxProgramDb for XpxDb {
    fn xpx_program_settings(&self) -> &ProgramSettings {
        &self.program_settings
    }

    fn xpx_probes_file(&self) -> Option<File> {
        self.probes_file()
    }

    fn xpx_extra_paths(&self) -> &[SystemPathBuf] {
        &self.extra_paths
    }
}

fn resolve_system_paths(
    paths: &[PathBuf],
    system: &dyn System,
    fallback_root: &SystemPath,
) -> Result<Vec<SystemPathBuf>> {
    if paths.is_empty() {
        return Ok(vec![fallback_root.to_path_buf()]);
    }
    resolve_optional_paths(paths, system)
}

fn resolve_optional_paths(paths: &[PathBuf], system: &dyn System) -> Result<Vec<SystemPathBuf>> {
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        out.push(canonical_or_absolute_path(path, system)?);
    }
    Ok(out)
}

type ResolvedEnv = (
    Option<PythonEnvironment>,
    Vec<SystemPathBuf>,
    Option<SystemPathBuf>,
    Option<PythonVersionWithSource>,
);

fn resolve_environment(
    mode: &EnvironmentMode,
    project_root: &SystemPath,
    system: &dyn System,
) -> Result<ResolvedEnv> {
    let env = match mode {
        EnvironmentMode::OfflineHermetic => None,
        EnvironmentMode::AutoDiscover => PythonEnvironment::discover(Some(project_root), system)
            .map_err(|err| anyhow!("failed to discover Python environment: {err}"))?,
        EnvironmentMode::Explicit(path) => {
            // Preserve symlinks on explicit `--python` paths (e.g., `.venv/bin/python` is a
            // symlink to `/usr/bin/python3.12`; dereferencing it before `PythonEnvironment::new`
            // would lose the virtual environment's `pyvenv.cfg` and `site-packages`!).
            let sys_path = absolute_preserving_symlinks(path, system.current_directory())?;
            Some(
                PythonEnvironment::new(&sys_path, SysPrefixPathOrigin::PythonCliFlag, system)
                    .map_err(|err| {
                        anyhow!(
                            "failed to resolve explicit Python environment `{}`: {err}",
                            path.display()
                        )
                    })?,
            )
        }
    };

    let Some(env) = env else {
        return Ok((None, Vec::new(), None, None));
    };

    let site_packages = env
        .site_packages_paths(system)
        .map_err(|err| anyhow!("failed to inspect site-packages: {err}"))?;
    let layout_version = site_packages.python_version_from_layout();
    let meta_version = env.python_version_from_metadata().cloned();
    let real_stdlib = env.real_stdlib_path(system).ok();

    Ok((
        Some(env),
        site_packages.into_vec(),
        real_stdlib,
        meta_version.or(layout_version),
    ))
}

fn resolve_python_version(
    explicit: Option<PythonVersion>,
    discovered: Option<PythonVersionWithSource>,
) -> PythonVersionWithSource {
    if let Some(version) = explicit {
        return PythonVersionWithSource {
            version,
            source: PythonVersionSource::Cli,
        };
    }
    discovered.unwrap_or_default()
}
