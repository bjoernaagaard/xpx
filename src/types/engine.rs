//! Pick the parser before building an AST. Ruff's indexed module cannot be built
//! from a standalone Parsed, so use its streaming lexer for the import gate.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, anyhow};
use ruff_db::system::{OsSystem, System, SystemPath, SystemPathBuf};
use ruff_notebook::Notebook;
use ruff_python_ast::token::TokenKind;
use ruff_python_parser::{Mode, lexer::lex};
use rustc_hash::FxHashMap;
use unicode_normalization::UnicodeNormalization;

use super::db::{
    canonical_existing_system_path, canonical_or_absolute_path, nearest_non_package_parent,
    roots_for_system,
};
use super::overlay::{Buffer, BufferSource, buffer_path};
use super::stubs::{BUNDLED_STUB_LIBRARIES, has_first_party_module};
use super::{
    EnvironmentMode, OverlaySystem, TargetLoadError, TyConfig, XpxDb, build_ty_rayon_pool,
    virtual_stub_root,
};
use crate::baseline::git::Revision;
use crate::checker::ModuleInput;
use crate::config::{Config, TypeCheckMode};
use crate::registry::{Pack, PackSet, RuleSet};
use crate::{CheckOptions, FileCheckResult, io_failure};

#[cfg(test)]
thread_local! {
    pub(super) static DBS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn install<T: Send>(jobs: usize, check: impl FnOnce() -> T + Send) -> Result<T> {
    // Reuse the default pool across library / golden calls. Rayon reads RAYON_NUM_THREADS.
    static DEFAULT: OnceLock<Result<rayon::ThreadPool, String>> = OnceLock::new();
    if jobs != 0 {
        return Ok(build_ty_rayon_pool(jobs)?.install(check));
    }
    let pool = DEFAULT.get_or_init(|| build_ty_rayon_pool(0).map_err(|e| e.to_string()));
    Ok(pool.as_ref().map_err(|e| anyhow!("{e}"))?.install(check))
}

/// Runs a single-file typed check on a dedicated 1-thread pool with `ruff_db::STACK_SIZE`
/// instead of spinning up a full CPU-count worker pool for serial work.
pub(crate) fn install_single<T: Send>(check: impl FnOnce() -> T + Send) -> Result<T> {
    static SINGLE: OnceLock<Result<rayon::ThreadPool, String>> = OnceLock::new();
    let pool = SINGLE.get_or_init(|| build_ty_rayon_pool(1).map_err(|e| e.to_string()));
    Ok(pool.as_ref().map_err(|e| anyhow!("{e}"))?.install(check))
}

/// Check a golden buffer with vendored typeshed and conditional stubs only.
/// The virtual path still drives pack settings and diagnostic locations.
pub fn check_source_hermetic(
    source: &str,
    path: &Path,
    rules: &RuleSet,
    config: &Config,
) -> FileCheckResult {
    check_fixture_hermetic(source, path, rules, config, None)
}

/// Resolve imports from a fixture's project when supplied, keeping the virtual
/// path for rule configuration and diagnostics. Never discover site packages.
pub fn check_fixture_hermetic(
    source: &str,
    path: &Path,
    rules: &RuleSet,
    config: &Config,
    fixture: Option<&Path>,
) -> FileCheckResult {
    let rules = config.rule_set_for_path(rules, path);
    if rules.type_packs().is_empty() {
        return crate::check_buffer(source, path, &rules, &crate::Session::source(config));
    }
    install(0, || {
        let mut session = crate::Session::source(config);
        session.engine.hermetic = Some(fixture.map_or(Hermetic::Isolated, Hermetic::Fixture));
        crate::check_buffer(source, path, &rules, &session)
    })
    .unwrap_or_else(|err| io_failure(path, err.to_string()))
}

pub(crate) type SharedDb = OnceLock<Result<Mutex<XpxDb>, String>>;
type ScopedDbKey = (SystemPathBuf, Vec<SystemPathBuf>);
const MAX_SCOPED_DBS: usize = 8;

#[derive(Default)]
struct ScopedDbCache {
    tick: u64,
    entries: FxHashMap<ScopedDbKey, (u64, Arc<SharedDb>)>,
}

impl ScopedDbCache {
    fn get_or_insert(&mut self, key: ScopedDbKey) -> Arc<SharedDb> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some((last_used, existing)) = self.entries.get_mut(&key) {
            *last_used = tick;
            return Arc::clone(existing);
        }
        if self.entries.len() >= MAX_SCOPED_DBS
            && let Some(evict) = self
                .entries
                .iter()
                .min_by_key(|(_, (last_used, _))| *last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&evict);
        }
        let entry = Arc::new(OnceLock::new());
        self.entries.insert(key, (tick, Arc::clone(&entry)));
        entry
    }
}

#[derive(Clone, Copy)]
enum TargetRegistration {
    All,
    Scoped,
    Single,
}

#[derive(Clone, Copy)]
struct History<'a> {
    revision: &'a Revision,
    root: &'a Path,
    old: &'a str,
}

struct Target {
    system: OverlaySystem,
    project: SystemPathBuf,
    path: SystemPathBuf,
    local_library: Option<SystemPathBuf>,
}

impl Target {
    fn source_roots(&self) -> Vec<SystemPathBuf> {
        let project = self
            .path
            .starts_with(&self.project)
            .then_some(self.project.as_std_path());
        let mut roots = roots_for_system(
            &self.system,
            project,
            &[self.path.as_std_path().to_path_buf()],
        );
        if let Some(parent) = &self.local_library
            && !roots.contains(parent)
        {
            roots.insert(0, parent.to_path_buf());
        }
        roots
    }

    fn shared(&self) -> bool {
        self.path.starts_with(&self.project) && self.local_library.is_none()
    }
}

#[derive(Clone, Copy)]
enum Hermetic<'a> {
    Isolated,
    Fixture(&'a Path),
}

#[derive(Default)]
pub(crate) struct Activation {
    pub typed: Option<PackSet>,
    // Even a negative reachability result can change with an imported file.
    pub checked_imports: bool,
}

pub(crate) struct Engine<'a> {
    options: Option<&'a CheckOptions>,
    files: &'a [PathBuf],
    history: Option<History<'a>>,
    shared: SharedDb,
    scoped_dbs: Mutex<ScopedDbCache>,
    cwd: OnceLock<Result<SystemPathBuf, String>>,
    canonical_files: OnceLock<Vec<SystemPathBuf>>,
    local_libraries: Mutex<FxHashMap<(SystemPathBuf, SystemPathBuf), Option<SystemPathBuf>>>,
    solver_imports: SolverImports,
    hermetic: Option<Hermetic<'a>>,
    buffered: bool,
    pub(crate) repository: Option<&'a Path>,
    pub(crate) open: Option<&'a BufferSource<'a>>,
}

impl<'a> Engine<'a> {
    pub fn new(options: Option<&'a CheckOptions>, files: &'a [PathBuf]) -> Self {
        Self {
            options,
            files,
            history: None,
            shared: OnceLock::new(),
            scoped_dbs: Mutex::new(ScopedDbCache::default()),
            cwd: OnceLock::new(),
            canonical_files: OnceLock::new(),
            local_libraries: Mutex::new(FxHashMap::default()),
            solver_imports: SolverImports::default(),
            hermetic: None,
            buffered: files.is_empty(),
            repository: None,
            open: None,
        }
    }

    pub fn historical(
        options: &'a CheckOptions,
        revision: &'a Revision,
        root: &'a Path,
        old: &'a str,
    ) -> Self {
        Self {
            history: Some(History {
                revision,
                root,
                old,
            }),
            repository: Some(root),
            buffered: false,
            ..Self::new(Some(options), &revision.targets)
        }
    }

    pub fn for_edits(&self) -> Self {
        Self {
            buffered: true,
            repository: self.repository,
            open: self.open,
            history: self.history,
            hermetic: self.hermetic,
            ..Self::new(self.options, self.files)
        }
    }

    pub fn update(
        &mut self,
        text: &str,
        map: &ruff_diagnostics::SourceMap,
    ) -> Result<(), crate::FileIoError> {
        if let Some(Ok(db)) = self.shared.get_mut() {
            db.get_mut()
                .expect("private edit database has no concurrent users")
                .update_buffer(text, map)?;
        }
        Ok(())
    }

    fn project_root(&self, config: &Config, os: &OsSystem) -> Result<SystemPathBuf> {
        if let Some(repo) = self.repository
            && config.project_root().as_os_str().is_empty()
        {
            return canonical_or_absolute_path(repo, os);
        }
        let root = canonical_or_absolute_path(config.project_root(), os)?;
        if let Some(repo) = self.repository {
            let repo = canonical_or_absolute_path(repo, os)?;
            if !root.starts_with(&repo) {
                return Ok(repo);
            }
        }
        Ok(root)
    }

    /// A typed parse can additionally activate
    /// rules whose producer is in a different project module.
    pub fn active(
        &self,
        source: &str,
        notebook: Option<&Notebook>,
        rules: &RuleSet,
        path: &Path,
        config: &Config,
    ) -> Activation {
        let mut packs = rules.type_packs();
        if packs.is_empty()
            || self
                .options
                .is_some_and(|o| o.type_check == TypeCheckMode::Off)
        {
            return Activation::default();
        }
        if notebook.is_some() {
            packs.remove(Pack::Policy);
            packs.remove(Pack::Untangle);
        } else if packs.contains(Pack::Untangle)
            && !crate::rules::untangle::dotted_symbol_alias::production_module(config, path)
        {
            packs.remove(Pack::Untangle);
        }
        if packs.is_empty() {
            return Activation::default();
        }
        let always = (self.buffered && packs.contains(Pack::Policy))
            || Pack::ALL
                .iter()
                .any(|&p| packs.contains(p) && p.meta().every_file && p != Pack::Untangle);
        let mut solver = SolverCandidate::default();
        let direct = match notebook {
            Some(nb) => {
                let mut found = false;
                for range in nb.cell_offsets().content_ranges() {
                    found |= imports(&source[range], Mode::Ipython, packs, &mut solver);
                }
                found
            }
            None => imports(source, Mode::Module, packs, &mut solver),
        };
        let mut project = PackSet::default();
        let checked_imports =
            solver.usage == SolverUse::Solution && !solver.direct && !solver.imports.is_empty();
        if checked_imports && self.project_may_use_scipy(&solver, path, config) {
            project.insert(Pack::Scipy);
        }
        Activation {
            typed: (always || direct || !project.is_empty()).then_some(project),
            checked_imports,
        }
    }

    // The target list is not the import graph: pre-commit often supplies only
    // consumers. Follow import hints in the same source roots as inference.
    fn project_may_use_scipy(
        &self,
        solver: &SolverCandidate<'_>,
        path: &Path,
        config: &Config,
    ) -> bool {
        if matches!(self.hermetic, Some(Hermetic::Isolated)) {
            return false;
        }
        let historical;
        let (cache, path) = if let Some(history) = &self.history {
            historical = history.root.join(history.old);
            (&history.revision.solver_imports, historical.as_path())
        } else {
            (&self.solver_imports, path)
        };
        let Ok(target) = self.target(path, config, None) else {
            return true;
        };
        cache.may_reach_scipy(&target, solver)
    }

    fn cached_cwd(&self) -> Result<SystemPathBuf> {
        let cwd = self.cwd.get_or_init(|| {
            std::env::current_dir()
                .map_err(|err| err.to_string())
                .and_then(|dir| {
                    SystemPathBuf::from_path_buf(dir)
                        .map_err(|_| "non-UTF-8 current directory".to_string())
                })
        });
        cwd.clone().map_err(|err| anyhow!("{err}"))
    }

    fn canonical_files(&self, system: &OsSystem) -> &[SystemPathBuf] {
        self.canonical_files.get_or_init(|| {
            self.files
                .iter()
                .filter_map(|path| canonical_existing_system_path(path, system).ok())
                .collect()
        })
    }

    fn local_library_for(
        &self,
        system: &OverlaySystem,
        project: &SystemPath,
        parent: &SystemPath,
    ) -> Option<SystemPathBuf> {
        let cacheable = self.hermetic.is_none() && self.history.is_none() && self.open.is_none();
        if cacheable
            && let Some(cached) = self
                .local_libraries
                .lock()
                .expect("local library cache lock")
                .get(&(project.to_path_buf(), parent.to_path_buf()))
        {
            return cached.clone();
        }
        let shadows = |dir: &SystemPath| {
            dir != project
                && dir != project.join("src").as_path()
                && BUNDLED_STUB_LIBRARIES
                    .iter()
                    .any(|name| has_first_party_module(system, dir, name))
        };
        // A package adapter such as pkg/polars.py is not a top-level module.
        let base = nearest_non_package_parent(system, parent);
        let result = (base.starts_with(project) && system.is_directory(&base) && shadows(&base))
            .then_some(base);
        if cacheable {
            self.local_libraries
                .lock()
                .expect("local library cache lock")
                .insert(
                    (project.to_path_buf(), parent.to_path_buf()),
                    result.clone(),
                );
        }
        result
    }

    fn target(&self, path: &Path, config: &Config, buffer: Option<Buffer>) -> Result<Target> {
        let cwd = self.cached_cwd()?;
        let mut system = OverlaySystem::new(
            OsSystem::new(&cwd),
            virtual_stub_root().to_path_buf(),
            &BTreeSet::new(),
            false,
        );
        let mut project = self.project_root(config, system.os())?;
        if let Some(history) = &self.history {
            system.snapshot = Some(history.revision.snapshot(history.root)?);
        }
        let raw = SystemPath::from_std_path(path).context("non-UTF-8 input path")?;
        let target = if let Some(Hermetic::Fixture(fixture)) = self.hermetic {
            let name = canonical_or_absolute_path(fixture, &system)?;
            let dir = name.parent().context("missing fixture parent")?;
            project = nearest_non_package_parent(&system, dir);
            name
        } else if self.hermetic.is_some() {
            let name = SystemPath::absolute(raw, &cwd);
            system.isolate(&name)?;
            name
        } else if self.history.is_some() {
            system.canonicalize_path(raw.simplified())?
        } else {
            buffer_path(system.os(), &cwd.join(raw))
        };
        system.open = self.open.map(|snapshot| snapshot());
        if let Some(input) = buffer {
            system.buffer = Some(Arc::new((target.clone(), input)));
        }
        // A bundled site-packages stub wins over ty's ancestor fallback. Only a
        // script with a local library needs its own first-party search path.
        let local_library = target
            .parent()
            .and_then(|parent| self.local_library_for(&system, &project, parent));
        Ok(Target {
            system,
            project,
            path: target,
            local_library,
        })
    }

    fn database(
        &self,
        target: Target,
        config: &Config,
        registration: TargetRegistration,
    ) -> Result<XpxDb> {
        let roots = target.source_roots();
        let scoped_targets = if matches!(registration, TargetRegistration::Scoped)
            && !self.buffered
            && self.history.is_none()
            && self.hermetic.is_none()
        {
            Some(
                self.canonical_files(target.system.os())
                    .iter()
                    .filter(|path| roots.iter().any(|root| path.starts_with(root)))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        let Target {
            system,
            project,
            path,
            ..
        } = target;
        let target = [path.into_std_path_buf()];
        let python = self
            .options
            .and_then(|o| o.python.clone())
            .or_else(|| config.resolved_python());
        let environment = if self.hermetic.is_some() {
            EnvironmentMode::OfflineHermetic
        } else if let Some(python) = python {
            EnvironmentMode::Explicit(python)
        } else {
            EnvironmentMode::AutoDiscover
        };
        let settings = TyConfig {
            environment,
            project_root: Some(project.into_std_path_buf()),
            src_roots: roots
                .into_iter()
                .map(SystemPathBuf::into_std_path_buf)
                .collect(),
            python_version: self
                .options
                .and_then(|o| o.python_version)
                .or_else(|| config.python_version()),
            ..TyConfig::default()
        };
        let db = XpxDb::with_system(&settings, system)?;
        if self.buffered
            && !crate::notebook::has_notebook_extension(&target[0])
            && self.history.is_none()
            && let Some(options) = self
                .options
                .filter(|o| o.rule_set.type_packs().contains(Pack::Policy))
        {
            super::architecture::validate_modules(&db, options)?;
        }
        if let Some(scoped) = scoped_targets {
            db.promote_explicit_targets(&scoped);
        } else if !self.buffered && matches!(registration, TargetRegistration::All) {
            db.register_explicit_targets(self.files);
        } else {
            db.register_explicit_targets(&target);
        }
        Ok(db)
    }

    /// Resolve contracts before workers start, even when no file contains an import.
    pub fn validate_architecture(&self) -> Result<()> {
        let Some(options) = self.options.filter(|o| {
            o.type_check != TypeCheckMode::Off && o.rule_set.type_packs().contains(Pack::Policy)
        }) else {
            return Ok(());
        };
        let config = &options.config;
        if !self.files.is_empty()
            && self
                .files
                .iter()
                .all(|path| crate::notebook::has_notebook_extension(path))
        {
            return Ok(());
        }
        let target = self.target(config.project_root(), config, None)?;
        let registration = if target.shared() {
            TargetRegistration::All
        } else {
            TargetRegistration::Single
        };
        let db = self.database(target, config, registration)?;
        super::architecture::validate_modules(&db, options)?;
        self.shared.get_or_init(|| Ok(Mutex::new(db)));
        Ok(())
    }

    fn scoped_db(&self, key: ScopedDbKey) -> Arc<SharedDb> {
        self.scoped_dbs
            .lock()
            .expect("scoped database cache lock")
            .get_or_insert(key)
    }

    pub fn check(
        &self,
        source: &str,
        notebook: Option<&Notebook>,
        path: &Path,
        config: &Config,
        check: impl FnOnce(ModuleInput<'_>) -> FileCheckResult,
    ) -> FileCheckResult {
        // A Salsa cycle can unwind through the checker. All per-file borrows and
        // the worker's database handle are dropped before returning the error.
        ruff_db::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.check_inner(source, notebook, path, config, check)
        }))
        .unwrap_or_else(|error| io_failure(path, error.to_diagnostic_message(Some(path.display()))))
    }

    fn check_inner(
        &self,
        source: &str,
        notebook: Option<&Notebook>,
        path: &Path,
        config: &Config,
        check: impl FnOnce(ModuleInput<'_>) -> FileCheckResult,
    ) -> FileCheckResult {
        let historical;
        let (shared, target) = if let Some(history) = &self.history {
            historical = history.root.join(history.old);
            (&history.revision.db, historical.as_path())
        } else {
            (&self.shared, path)
        };
        // An .ipynb alias can point at a file without a notebook extension.
        // Preserve the validated cells without changing how other targets import it.
        let alias = notebook.is_some()
            && if self.history.is_some() {
                !crate::notebook::has_notebook_extension(target)
            } else {
                target.is_symlink()
            };
        let buffer =
            (alias || (self.buffered && self.shared.get().is_none())).then(|| match notebook {
                Some(nb) => Buffer::Notebook(Box::new(nb.clone())),
                None => Buffer::Python(source.to_owned()),
            });
        let prepared = match self.target(target, config, buffer) {
            Ok(prepared) => prepared,
            Err(error) => return io_failure(path, error.to_string()),
        };
        let local = SharedDb::new();
        let pooled;
        let registration;
        let scoped: &SharedDb = if self.buffered {
            registration = TargetRegistration::Single;
            &self.shared
        } else if alias {
            registration = TargetRegistration::Single;
            &local
        } else if prepared.shared() {
            registration = TargetRegistration::All;
            shared
        } else if self.history.is_some()
            || self.open.is_some()
            || self.hermetic.is_some()
            || prepared.local_library.is_some()
        {
            registration = TargetRegistration::Single;
            &local
        } else {
            let key = (prepared.project.clone(), prepared.source_roots());
            registration = TargetRegistration::Scoped;
            pooled = self.scoped_db(key);
            pooled.as_ref()
        };
        let db = scoped.get_or_init(|| {
            self.database(prepared, config, registration)
                .map(Mutex::new)
                .map_err(|err| err.to_string())
        });
        let db = match db {
            Ok(db) => db
                .lock()
                .expect("only cloning the Salsa handle holds the database lock")
                .clone(),
            Err(err) => return io_failure(path, err.to_owned()),
        };
        let file = match db.open_target_file(db.buffer_path().unwrap_or(target)) {
            Ok(file) => file,
            Err(err) => return io_failure(path, err.message),
        };
        let loaded = match db.load_opened_file(file, path, true) {
            Ok(loaded) => loaded,
            Err(TargetLoadError::Io(err)) => return io_failure(path, err.message),
            Err(TargetLoadError::Syntax(err)) => {
                return FileCheckResult {
                    syntax_error: Some(err),
                    ..FileCheckResult::default()
                };
            }
        };
        if loaded.source.as_str() != source || loaded.source.is_notebook() != notebook.is_some() {
            return io_failure(path, "source changed during typed analysis".into());
        }
        let parsed = loaded.parsed();
        let result = check(ModuleInput {
            module: parsed.syntax(),
            project_packs: PackSet::default(),
            tokens: parsed.tokens(&db),
            typed: Some((&db, file, parsed)),
        });
        if let Some(error) = db.snapshot_error() {
            return io_failure(path, error.to_owned());
        }
        result
    }
}

mod solver_imports;
pub(crate) use solver_imports::SolverImports;

#[derive(Default)]
struct SolverCandidate<'a> {
    imports: Vec<(TokenKind, &'a str)>,
    usage: SolverUse,
    direct: bool,
}

// A project helper must be called before its solution can be read.
// The import itself can come later, e.g. below a function definition.
#[derive(Default, PartialEq, Eq)]
enum SolverUse {
    #[default]
    None,
    Call,
    Solution,
}

// Inspect only root positions. A from-import's member list, aliases and relative
// imports cannot activate a library pack. The AST gate remains authoritative.
fn imports<'a>(
    source: &'a str,
    mode: Mode,
    packs: PackSet,
    solver: &mut SolverCandidate<'a>,
) -> bool {
    enum Position {
        Other,
        FromRoot,
        FromModule { matched: bool, scipy: bool },
        ImportRoot,
        ImportList,
    }
    let matches = |name: &str| {
        Pack::ALL.iter().any(|&pack| {
            packs.contains(pack)
                && pack.meta().import_roots.iter().any(|&candidate| {
                    name == candidate || (!name.is_ascii() && name.nfkc().eq(candidate.chars()))
                })
        })
    };
    let mut lexer = lex(source, mode);
    let mut position = Position::Other;
    let mut untangle_imported = false;
    let mut after_equal = false;
    let mut indent = 0u32;
    let mut nesting = 0u32;
    let mut after_dot = false;
    let mut in_import = false;
    let mut active = false;
    let check_solver = packs.contains(Pack::Scipy);
    loop {
        let kind = lexer.next_token();
        if kind.is_trivia() {
            continue;
        }
        if active && (!check_solver || solver.direct) {
            return true;
        }
        // Project imports have no fixed library root. Relative imports count too.
        if kind == TokenKind::Import && packs.contains(Pack::Policy) {
            active = true;
        }
        if packs.contains(Pack::Untangle) {
            match kind {
                TokenKind::Import => untangle_imported = true,
                TokenKind::Indent => indent += 1,
                TokenKind::Dedent => indent = indent.saturating_sub(1),
                TokenKind::Lpar | TokenKind::Lsqb | TokenKind::Lbrace => nesting += 1,
                TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace => {
                    nesting = nesting.saturating_sub(1);
                }
                TokenKind::Equal => after_equal = untangle_imported && indent == 0 && nesting == 0,
                TokenKind::Newline | TokenKind::Semi => after_equal = false,
                TokenKind::Dot if after_equal => active = true,
                _ => {}
            }
        }
        if check_solver {
            match kind {
                TokenKind::From | TokenKind::Import => in_import = true,
                TokenKind::Newline | TokenKind::Semi | TokenKind::EndOfFile if in_import => {
                    solver.imports.push((TokenKind::Newline, ""));
                    in_import = false;
                }
                TokenKind::Rpar if !in_import && solver.usage == SolverUse::None => {
                    solver.usage = SolverUse::Call;
                }
                _ if after_dot
                    && !in_import
                    && solver.usage == SolverUse::Call
                    && crate::rules::scipy::unchecked_solver_convergence::is_solution_field(
                        &source[lexer.current_range()],
                    ) =>
                {
                    solver.usage = SolverUse::Solution;
                }
                _ => {}
            }
            if in_import {
                solver.imports.push((kind, &source[lexer.current_range()]));
            }
            after_dot = kind == TokenKind::Dot;
        }
        position = match (kind, position) {
            (TokenKind::EndOfFile, _) => return active,
            (TokenKind::Newline | TokenKind::Semi, _) => Position::Other,
            // Wait for "import" so "yield from polars" and exception chaining stay cold.
            (TokenKind::From, _) => Position::FromRoot,
            (TokenKind::Import, Position::FromModule { matched, scipy }) => {
                active |= matched;
                solver.direct |= scipy;
                Position::Other
            }
            (TokenKind::Import, _) | (TokenKind::Comma, Position::ImportList) => {
                Position::ImportRoot
            }
            (_, Position::FromRoot) => {
                let name = &source[lexer.current_range()];
                Position::FromModule {
                    matched: matches(name),
                    scipy: check_solver && name == "scipy",
                }
            }
            (_, Position::ImportRoot) => {
                let name = &source[lexer.current_range()];
                solver.direct |= check_solver && name == "scipy";
                active |= matches(name);
                Position::ImportList
            }
            (_, current) => current,
        };
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[test]
fn editor_rechecks_unchanged_consumer_against_open_imports() {
    let project = tests::Project::new();
    let root = &project.0;
    let consumer = root.join("consumer.py");
    let helper = root.join("helper.py");
    let source = "import polars\nfrom helper import frame\nobserve_twice(frame)\n";
    let disk = "frame = 42\n";
    let lazy = "import polars as pl\nframe = pl.LazyFrame()\n";
    std::fs::write(&helper, lazy).expect("disk helper");
    let mut options = tests::options();
    install(1, || {
        let check = |text: Option<&str>, options: &CheckOptions| {
            let docs = std::iter::once((consumer.as_path(), source))
                .chain(text.map(|text| (helper.as_path(), text)));
            let open = Arc::new(docs.collect());
            let result = crate::check_open_document(
                source,
                &consumer,
                options,
                &|| Arc::clone(&open),
                Some(root),
            );
            assert!(result.io_error.is_none(), "{result:?}");
            result
        };
        for (text, hits) in [(Some(disk), 0), (Some(lazy), 1), (Some(""), 0), (None, 1)] {
            let result = check(text, &options);
            assert!(result.used_types, "{result:?}");
            assert_eq!(result.diagnostics.len(), hits, "{result:?}");
        }
        std::fs::write(&helper, disk).expect("fix preview must use the unsaved import");
        options.fix = true;
        let result = check(Some(lazy), &options);
        assert_eq!(result.fixes_applied, 2, "{result:?}");
        assert_eq!(
            result.diff.expect("fix-all").fixed,
            source.replace("observe_twice", "observed")
        );
        assert_eq!(
            std::fs::read_to_string(&helper).expect("unchanged helper"),
            disk
        );
        assert!(!consumer.exists());
    })
    .expect("editor pool");
}

#[test]
fn editor_discovers_new_package_and_unsaved_transitive_import() {
    let project = tests::Project::new();
    let root = &project.0;
    let files = [
        (
            "consumer.py",
            "import polars\nfrom pkg import frame\nobserve(frame)\n",
        ),
        ("pkg/__init__.py", "from .helper import frame\n"),
        (
            "pkg/helper.py",
            "import polars as pl\nframe = pl.LazyFrame()\n",
        ),
    ]
    .map(|(name, text)| (root.join(name), text));
    let open = Arc::new(
        files
            .iter()
            .map(|(path, text)| (path.as_path(), *text))
            .collect(),
    );
    let (path, source) = &files[0];
    let result = install(1, || {
        crate::check_open_document(
            source,
            path,
            &tests::options(),
            &|| Arc::clone(&open),
            Some(root),
        )
    })
    .expect("editor pool");
    assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    assert!(!root.join("pkg").exists());
}

#[cfg(unix)]
#[test]
fn editor_resolves_symlinked_modules_and_new_files_in_linked_packages() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let project = tests::Project::new();
    let root = &project.0;
    let real = root.join("real");
    fs::create_dir(&real).expect("real package");
    fs::write(real.join("__init__.py"), "").expect("init");
    fs::write(real.join("impl.py"), "frame = 42\n").expect("disk helper");
    symlink("real/impl.py", root.join("helper.py")).expect("link module");
    symlink("real", root.join("pkg")).expect("link package");
    let source = "import polars\nfrom helper import frame\nfrom pkg.new import other\nobserve(frame)\nobserve(other)\n";
    let files = [
        (root.join("consumer.py"), source),
        (
            real.join("impl.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        ),
        (
            root.join("pkg/new.py"),
            "from .impl import frame as other\n",
        ),
    ];
    let open = Arc::new(
        files
            .iter()
            .map(|(path, text)| (path.as_path(), *text))
            .collect(),
    );
    let result = install(1, || {
        crate::check_open_document(
            source,
            &files[0].0,
            &tests::options(),
            &|| Arc::clone(&open),
            Some(root),
        )
    })
    .expect("pool");
    assert_eq!(result.diagnostics.len(), 2, "{result:?}");

    let cwd = SystemPath::from_std_path(root).expect("UTF-8");
    let mut system = OverlaySystem::new(
        OsSystem::new(cwd),
        virtual_stub_root().to_path_buf(),
        &BTreeSet::new(),
        false,
    );
    system.open = Some(open);
    let linked = cwd.join("pkg");
    let mut entries = system
        .read_directory(&linked)
        .expect("listing")
        .map(|entry| entry.expect("child").path().to_path_buf())
        .collect::<Vec<_>>();
    entries.sort();
    assert_eq!(
        entries,
        ["__init__.py", "impl.py", "new.py"].map(|name| linked.join(name))
    );
    let real = system
        .os()
        .canonicalize_path(&cwd.join("real"))
        .expect("real package");
    assert_eq!(
        system
            .canonicalize_path(&linked.join("new.py"))
            .expect("virtual leaf"),
        real.join("new.py")
    );
    assert!(system.is_same_file(&linked, &real).expect("same package"));
}

#[test]
fn untangle_skips_non_production_files_and_nested_assignments() {
    let config = Config::default();
    let engine = Engine::new(None, &[]);
    let rules = RuleSet::from_selectors(&["untangle".to_string()], &[]).expect("typed alias rule");
    let active = |path: &str, source: &str| {
        engine
            .active(source, None, &rules, Path::new(path), &config)
            .typed
            .is_some()
    };
    let alias = "import lib\nx = lib.x\n";
    assert!(active("app.py", alias));
    for path in ["__init__.py", "app.pyi", "tests/main.py", "test_api.py"] {
        assert!(!active(path, alias), "{path}");
    }
    assert!(!active("app.py", "import lib\ndef f():\n    x = lib.x\n"));
    assert!(!active("app.py", "import lib\nf(x=lib.x)\n"));
}

#[test]
fn scipy_project_gate_ignores_dotted_imports_and_cold_projects() {
    let root = tests::Project::new();
    let files = [root.0.join("helper.py"), root.0.join("consumer.py")];
    let config = Config::default_with_root(&root.0);
    let rules =
        RuleSet::from_selectors(&["scipy/unchecked-solver-convergence".into()], &[]).unwrap();
    let source = "def consume(): return run().x\nfrom helper import run\n";
    std::fs::write(&files[1], source).unwrap();
    std::fs::write(&files[0], "# import scipy\nfrom .scipy import run\n").unwrap();
    let cold = Engine::new(None, &files);
    for input in [source, "import os\nprint(point.x, point.y)\n"] {
        assert!(
            cold.active(input, None, &rules, &files[1], &config)
                .typed
                .is_none()
        );
    }
    std::fs::write(&files[0], "from scipy.optimize import minimize\n").unwrap();
    std::fs::write(root.0.join("points.py"), "class Point: pass\n").unwrap();
    let warm = Engine::new(None, &files);
    for input in [
        "from points import Point\np = Point()\nprint(p.x)\n",
        "import os\np = point()\nprint(p.x)\n",
        "setup()\nimport foo.x\n",
        "setup()\nfrom foo.y import solve\n",
        "obj.x\n",
        "import os\nprint(point.x)\n",
    ] {
        assert!(
            warm.active(input, None, &rules, &files[1], &config)
                .typed
                .is_none()
        );
    }
    assert!(
        warm.active(source, None, &rules, &files[1], &config)
            .typed
            .unwrap()
            .contains(Pack::Scipy)
    );
}

#[test]
fn scipy_gate_follows_unsaved_imports_without_typing_unrelated_buffers() {
    let root = tests::Project::new();
    let consumer = root.0.join("consumer.py");
    let helper = root.0.join("helper.py");
    let source = "from helper import run\nx = run(f).x\n";
    let options = CheckOptions {
        rule_set: RuleSet::from_selectors(&["scipy/unchecked-solver-convergence".into()], &[])
            .unwrap(),
        ..CheckOptions::default()
    };
    install(1, || {
        for (text, expected) in [
            ("def run(f): return point(f)\n", false),
            (
                "from scipy.optimize import minimize\ndef run(f): return minimize(f, [1.])\n",
                true,
            ),
        ] {
            let open = Arc::new(
                [(consumer.as_path(), source), (helper.as_path(), text)]
                    .into_iter()
                    .collect(),
            );
            let result = crate::check_open_document(
                source,
                &consumer,
                &options,
                &|| Arc::clone(&open),
                Some(&root.0),
            );
            assert!(result.depends_on_imports(), "{result:?}");
            assert_eq!(result.used_types, expected, "{result:?}");
            assert_eq!(
                result.diagnostics.len(),
                usize::from(expected),
                "{result:?}"
            );
        }
    })
    .unwrap();
}

#[test]
fn editor_skips_snapshot_when_no_typed_import_is_active() {
    let source = "x = 42\n";
    let result = install(1, || {
        crate::check_open_document(
            source,
            Path::new("source.py"),
            &tests::options(),
            &|| panic!("pure analysis should never need an overlay"),
            None,
        )
    })
    .expect("pool");
    assert!(!result.used_types && result.io_error.is_none());
}
