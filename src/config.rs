use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::marker::PhantomData;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ruff_python_ast::{ModModule, PythonVersion};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde::de::{self, MapAccess, Visitor, value::MapAccessDeserializer};

use crate::architecture::Architecture;
use crate::diagnostic::OutputFormat;
use crate::policy::{Policies, RawPolicy};
pub use crate::references::CollectedReferences;
use crate::references::{
    CollectionMode, ReferenceExtractFlags, collect_references_with_sources,
    collect_references_with_sources_map, normalize_banned_word, reference_python_files_map,
};
use crate::registry::{
    Pack, PackSet, RuleMeta, RuleSet, Severity, is_known_selector, matches_selector,
};
use crate::versions::{LibraryVersions, has_project_boundary};

/// Default directory and artifact patterns excluded during directory traversal when `exclude` is
/// not explicitly overridden in configuration.
pub const DEFAULT_EXCLUDES: &[&str] = &[
    ".bzr",
    ".direnv",
    ".eggs",
    ".git",
    ".git-rewrite",
    ".hg",
    ".ipynb_checkpoints",
    ".mypy_cache",
    ".nox",
    ".pants.d",
    ".pytest_cache",
    ".pytype",
    ".ruff_cache",
    ".svn",
    ".tox",
    ".venv",
    "__pycache__",
    "__pypackages__",
    "_build",
    "buck-out",
    "build",
    "dist",
    "node_modules",
    "site-packages",
    "venv",
];

/// Minimum post-fix diagnostic severity that causes `xpx check` to exit with code `1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum FailOn {
    Error,
    Warning,
    Info,
    Hint,
    Never,
}

impl FailOn {
    #[inline]
    #[must_use]
    pub const fn threshold(self) -> Option<Severity> {
        match self {
            Self::Error => Some(Severity::Error),
            Self::Warning => Some(Severity::Warning),
            Self::Info => Some(Severity::Info),
            Self::Hint => Some(Severity::Hint),
            Self::Never => None,
        }
    }

    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
            Self::Never => "never",
        }
    }
}

/// Control whether type-aware (`requires_types`) rules run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum TypeCheckMode {
    /// Run type-aware rules when enabled and supported by this build.
    #[default]
    Auto,
    /// Disable type-aware rules and run pure AST/semantic checks only.
    Off,
}

/// Configuration under `[references]` (`xpx.toml`) or `[tool.xpx.references]` (`pyproject.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReferencesConfig {
    pub citation_paths: Vec<PathBuf>,
    pub name_paths: Vec<PathBuf>,
    pub surname_reference_paths: Vec<PathBuf>,
    pub title_acronym_paths: Vec<PathBuf>,
    pub banned_words: Vec<String>,
    pub surname_directory: Option<PathBuf>,
    pub allowed_names: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
enum ExcludeScope {
    ProjectRelative,
    BasenameOnly,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(try_from = "String", bound = "")]
pub(crate) struct Named<T: ValueEnum>(pub(crate) T);

impl<T: ValueEnum> TryFrom<String> for Named<T> {
    type Error = String;

    fn try_from(raw: String) -> std::result::Result<Self, Self::Error> {
        T::from_str(&raw, false).map(Self)
    }
}

struct TableOnlyVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for TableOnlyVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a TOML table")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}

fn deserialize_table_only<'de, T, D>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Deserialize<'de>,
    D: de::Deserializer<'de>,
{
    deserializer.deserialize_map(TableOnlyVisitor(PhantomData))
}

fn deserialize_opt_table_only<'de, T, D>(
    deserializer: D,
) -> std::result::Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: de::Deserializer<'de>,
{
    deserialize_table_only(deserializer).map(Some)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct RawReferencesConfig {
    citation_paths: Vec<String>,
    name_paths: Vec<String>,
    surname_reference_paths: Vec<String>,
    title_acronym_paths: Vec<String>,
    banned_words: Vec<String>,
    surname_directory: Option<String>,
    allowed_names: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Workflow {
    #[serde(alias = "feature-engineering")]
    feature_engineering: Option<bool>,
    #[serde(alias = "time-series")]
    time_series: Option<bool>,
    target: Option<String>,
    #[serde(alias = "prediction-cutoff")]
    prediction_cutoff: Option<String>,
    features: Vec<Feature>,
    source: Option<String>,
    #[serde(alias = "group-keys")]
    group_keys: Option<Vec<String>>,
    #[serde(alias = "prior-only")]
    prior_only: Option<bool>,
    pub(crate) gaps: bool,
    pub(crate) intermittent: bool,
    #[serde(skip)]
    root: PathBuf,
    #[serde(skip)]
    canonical_root: Option<PathBuf>,
}

struct ManifestSearch<'a> {
    start: &'a Path,
    select: &'a [String],
    ignore: &'a [String],
}

#[derive(Debug, Deserialize)]
struct Manifest {
    target: String,
    prediction_cutoff: String,
    features: Vec<Feature>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Feature {
    // Descriptive fields from the published manifest do not affect matching.
    #[serde(rename = "id")]
    _id: Option<de::IgnoredAny>,
    #[serde(rename = "name")]
    _name: Option<de::IgnoredAny>,
    #[serde(rename = "kind")]
    _kind: Option<de::IgnoredAny>,
    #[serde(rename = "column")]
    _column: Option<de::IgnoredAny>,
    owner: PathBuf,
    node: String,
    rolling: Option<Rolling>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rolling {
    source: String,
    #[serde(default, alias = "group-keys")]
    group_keys: Vec<String>,
    #[serde(default, alias = "prior-only")]
    prior_only: bool,
}

impl Workflow {
    fn set_root(&mut self, root: &Path) {
        self.root = root.to_path_buf();
        self.canonical_root = canonicalize_if_nonempty(&self.root);
        for f in &mut self.features {
            f.owner = normalize_lexical(&f.owner);
        }
    }

    fn declared(&self) -> bool {
        !self.features.is_empty()
            || self.source.is_some()
            || self.target.is_some()
            || self.group_keys.is_some()
            || self.prior_only.is_some()
            || self.prediction_cutoff.is_some()
    }

    fn packs(&self) -> PackSet {
        let mut packs = PackSet::default();
        if self.feature_engineering.unwrap_or_else(|| self.declared()) {
            packs.insert(Pack::FeatureEngineering);
        }
        if self.time_series.unwrap_or(self.gaps || self.intermittent) {
            packs.insert(Pack::TimeSeries);
        }
        packs
    }

    pub(crate) fn rolling(
        &self,
        path: &Path,
        node: &str,
        source: &str,
    ) -> Option<(&[String], bool)> {
        if self.features.is_empty() {
            return (self.source.as_ref().or(self.target.as_ref())? == source).then_some((
                self.group_keys.as_deref().unwrap_or_default(),
                self.prior_only.unwrap_or_default(),
            ));
        }
        let owner = project_relative_path(&self.root, self.canonical_root.as_deref(), path)?;
        let physical = self.canonical_root.as_ref().and_then(|root| {
            fs::canonicalize(path)
                .ok()?
                .strip_prefix(root)
                .ok()
                .map(Path::to_path_buf)
        });
        let mut entries = self.features.iter().filter(|f| {
            f.node == node && (f.owner == owner || physical.as_ref() == Some(&f.owner))
        });
        let rolling = entries.next()?.rolling.as_ref()?;
        (entries.next().is_none() && rolling.source == source)
            .then_some((&rolling.group_keys, rolling.prior_only))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct RawConfig {
    policy: Vec<RawPolicy>,
    #[serde(deserialize_with = "deserialize_opt_table_only")]
    architecture: Option<Architecture>,
    #[serde(deserialize_with = "deserialize_table_only")]
    canonical_apis: BTreeMap<String, toml::Value>,
    #[serde(deserialize_with = "deserialize_opt_table_only")]
    workflow: Option<Workflow>,
    select: Option<Vec<String>>,
    ignore: Option<Vec<String>>,
    per_file_ignores: BTreeMap<String, Vec<String>>,
    rules: BTreeMap<String, Named<Severity>>,
    fail_on: Option<Named<FailOn>>,
    min_severity: Option<Named<Severity>>,
    unsafe_fixes: Option<bool>,
    format: Option<Named<OutputFormat>>,
    exclude: Option<Vec<String>>,
    extend_exclude: Vec<String>,
    python_version: Option<String>,
    python: Option<String>,
    #[serde(deserialize_with = "deserialize_table_only")]
    references: RawReferencesConfig,
    #[serde(deserialize_with = "deserialize_table_only")]
    library_versions: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct PyProject {
    #[serde(default)]
    project: Option<toml::Value>,
    #[serde(default, deserialize_with = "deserialize_opt_table_only")]
    tool: Option<PyProjectTool>,
}

#[derive(Debug, Deserialize)]
struct PyProjectTool {
    #[serde(default, deserialize_with = "deserialize_opt_table_only")]
    xpx: Option<RawConfig>,
}

#[derive(Debug, Clone)]
struct CompiledPerFileIgnore {
    matcher: GlobSet,
    match_basename: bool,
    selectors: Vec<String>,
}

#[derive(Debug, Clone)]
struct CompiledExcludeEntry {
    matcher: GlobSet,
    match_full_prefix: bool,
    dir_only: bool,
}

#[derive(Debug, Clone)]
struct ResolvedReferencePath {
    lexical: PathBuf,
    canonical: Option<PathBuf>,
}

type PyprojectDepsCache = FxHashMap<(PathBuf, Option<PythonVersion>), Arc<LibraryVersions>>;

#[derive(Debug)]
struct CompiledMatchers {
    per_file_ignores: Vec<CompiledPerFileIgnore>,
    excludes: Vec<CompiledExcludeEntry>,
    citation_paths: Vec<ResolvedReferencePath>,
    name_paths: Vec<ResolvedReferencePath>,
    title_acronym_paths: Vec<ResolvedReferencePath>,
    surname_reference_paths: Vec<ResolvedReferencePath>,
    canonical_project_root: Option<PathBuf>,
    collected_references: OnceLock<CollectedReferences>,
    pyproject_deps_cache: Mutex<PyprojectDepsCache>,
}

/// Validated project configuration loaded from `xpx.toml`, `pyproject.toml`, or defaults.
#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) policies: Option<Arc<Policies>>,
    pub(crate) workflow: Option<Arc<Workflow>>,
    project_root: PathBuf,
    source_file: Option<PathBuf>,
    select: Option<Vec<String>>,
    ignore: Option<Vec<String>>,
    per_file_ignores: BTreeMap<String, Vec<String>>,
    rules: BTreeMap<String, Severity>,
    fail_on: Option<FailOn>,
    min_severity: Option<Severity>,
    unsafe_fixes: Option<bool>,
    format: Option<OutputFormat>,
    exclude: Option<Vec<String>>,
    extend_exclude: Vec<String>,
    python_version: Option<PythonVersion>,
    python: Option<PathBuf>,
    references: ReferencesConfig,
    pub targets: crate::upgrade::Targets,
    library_versions: Arc<LibraryVersions>,
    library_version_overrides: LibraryVersions,
    auto_discover_pyproject_deps: bool,
    fallback_deps_dir: Option<PathBuf>,
    compiled: Arc<CompiledMatchers>,
}

impl Default for Config {
    fn default() -> Self {
        Self::default_with_root(Path::new(""))
    }
}

static SHARED_DEFAULT: LazyLock<Config> = LazyLock::new(Config::default);

impl Config {
    /// Return a shared reference to the default (unconfigured) [`Config`].
    #[must_use]
    pub fn shared_default() -> &'static Self {
        &SHARED_DEFAULT
    }

    /// Construct a default configuration anchored at `project_root`.
    #[must_use]
    pub fn default_with_root(project_root: &Path) -> Self {
        let project_root = resolve_existing_or_lexical(project_root);
        let canonical_project_root = canonicalize_if_nonempty(&project_root);
        let excludes = compile_default_excludes();
        Self {
            project_root,
            source_file: None,
            policies: None,
            workflow: None,
            select: None,
            ignore: None,
            per_file_ignores: BTreeMap::new(),
            rules: BTreeMap::new(),
            fail_on: None,
            min_severity: None,
            unsafe_fixes: None,
            format: None,
            exclude: None,
            extend_exclude: Vec::new(),
            python_version: None,
            python: None,
            references: ReferencesConfig::default(),
            targets: crate::upgrade::Targets::default(),
            library_versions: Arc::new(LibraryVersions::default()),
            library_version_overrides: LibraryVersions::default(),
            auto_discover_pyproject_deps: false,
            fallback_deps_dir: None,
            compiled: Arc::new(CompiledMatchers {
                per_file_ignores: Vec::new(),
                excludes,
                citation_paths: Vec::new(),
                name_paths: Vec::new(),
                title_acronym_paths: Vec::new(),
                surname_reference_paths: Vec::new(),
                canonical_project_root,
                collected_references: OnceLock::new(),
                pyproject_deps_cache: Mutex::new(FxHashMap::default()),
            }),
        }
    }

    /// Construct a default configuration with explicit `[references].citation-paths`.
    #[must_use]
    pub fn with_citation_paths<I, P>(project_root: impl Into<PathBuf>, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<PathBuf>,
    {
        let citation_paths: Vec<PathBuf> = paths.into_iter().map(Into::into).collect();
        Self::with_references(
            project_root,
            ReferencesConfig {
                citation_paths,
                ..ReferencesConfig::default()
            },
        )
    }

    /// Construct a default configuration with explicit `[references]` settings.
    #[must_use]
    pub fn with_references(project_root: impl Into<PathBuf>, references: ReferencesConfig) -> Self {
        let root_buf = project_root.into();
        let mut config = Self::default_with_root(&root_buf);
        let citation_paths = compile_reference_paths(
            &config.project_root,
            config.compiled.canonical_project_root.as_deref(),
            &references.citation_paths,
        );
        let name_paths = compile_reference_paths(
            &config.project_root,
            config.compiled.canonical_project_root.as_deref(),
            &references.name_paths,
        );
        let title_acronym_paths = compile_reference_paths(
            &config.project_root,
            config.compiled.canonical_project_root.as_deref(),
            &references.title_acronym_paths,
        );
        let surname_reference_paths = compile_reference_paths(
            &config.project_root,
            config.compiled.canonical_project_root.as_deref(),
            &references.surname_reference_paths,
        );
        config.references = references;
        config.compiled = Arc::new(CompiledMatchers {
            per_file_ignores: Vec::new(),
            excludes: config.compiled.excludes.clone(),
            citation_paths,
            name_paths,
            title_acronym_paths,
            surname_reference_paths,
            canonical_project_root: config.compiled.canonical_project_root.clone(),
            collected_references: OnceLock::new(),
            pyproject_deps_cache: Mutex::new(FxHashMap::default()),
        });
        config
    }

    /// Discover configuration by walking up from `paths` (or CWD when checking default `.`/stdin).
    ///
    /// In each directory, `xpx.toml` takes precedence over `pyproject.toml`. A `pyproject.toml`
    /// without `[tool.xpx]` is skipped for tool settings so discovery continues to parent
    /// directories, while automatic `[project].dependencies` floors are resolved per file from
    /// each file's nearest Python project boundary (`pyproject.toml` defining `[project]`,
    /// `[tool.poetry]`, or `[build-system]`, malformed `pyproject.toml`, `setup.cfg`, or
    /// `setup.py`).
    pub fn discover(paths: &[PathBuf]) -> Result<Self> {
        Self::discover_for(paths, &[], &[])
    }

    pub fn discover_for(paths: &[PathBuf], select: &[String], ignore: &[String]) -> Result<Self> {
        let cwd =
            std::env::current_dir().context("failed to determine current working directory")?;
        let start_dir = discovery_start_dir(paths, &cwd);
        let search = ManifestSearch {
            start: &start_dir,
            select,
            ignore,
        };
        let mut nearest_project: Option<(PathBuf, toml::Value)> = None;
        let mut boundary_dir: Option<PathBuf> = None;

        for dir in start_dir.ancestors() {
            let xpx_toml = dir.join("xpx.toml");
            if probe_config_file(&xpx_toml)? {
                let mut config =
                    Self::load_xpx_file(&xpx_toml, dir, boundary_dir.is_none(), &search)?;
                config.auto_discover_pyproject_deps = true;
                if let Some((dep_dir, dep_doc)) = &nearest_project {
                    config.apply_pyproject_doc(dep_doc, dep_dir);
                    config.fallback_deps_dir = Some(dep_dir.clone());
                } else if let Some(boundary) = &boundary_dir {
                    config.fallback_deps_dir = Some(boundary.clone());
                }
                return Ok(config);
            }

            let pyproject = dir.join("pyproject.toml");
            if probe_config_file(&pyproject)? {
                let raw = fs::read_to_string(&pyproject).with_context(|| {
                    format!(
                        "failed to read configuration file `{}`",
                        pyproject.display()
                    )
                })?;
                let doc = parse_toml(&raw, Some(&pyproject))?;
                if let Some(mut config) =
                    Self::parse_pyproject_value(&doc, dir, Some(pyproject), Some(&search))?
                {
                    config.auto_discover_pyproject_deps = true;
                    if let Some((dep_dir, dep_doc)) = &nearest_project {
                        config.apply_pyproject_doc(dep_doc, dep_dir);
                        config.fallback_deps_dir = Some(dep_dir.clone());
                    } else if let Some(boundary) = &boundary_dir {
                        config.fallback_deps_dir = Some(boundary.clone());
                        config.library_versions = Arc::new(LibraryVersions::merge(
                            LibraryVersions::default(),
                            &config.library_version_overrides,
                        ));
                    }
                    return Ok(config);
                }
                if boundary_dir.is_none() && has_project_boundary(&doc) {
                    nearest_project = Some((dir.to_path_buf(), doc));
                    boundary_dir = Some(dir.to_path_buf());
                }
            }
            if boundary_dir.is_none()
                && (fs::symlink_metadata(dir.join("setup.cfg")).is_ok()
                    || fs::symlink_metadata(dir.join("setup.py")).is_ok())
            {
                boundary_dir = Some(dir.to_path_buf());
            }
        }

        let mut config = match nearest_project {
            Some((dep_dir, dep_doc)) => {
                let mut cfg = Self::default_with_root(&dep_dir);
                cfg.apply_pyproject_doc(&dep_doc, &dep_dir);
                cfg.fallback_deps_dir = Some(dep_dir);
                cfg
            }
            None => Self {
                fallback_deps_dir: boundary_dir,
                ..Self::default()
            },
        };
        config.auto_discover_pyproject_deps = true;
        config.with_manifest(&search)
    }

    pub fn selectors<'a>(
        &'a self,
        select: &'a [String],
        ignore: &'a [String],
    ) -> (Option<&'a [String]>, &'a [String]) {
        let select = if select.is_empty() {
            self.select()
        } else {
            Some(select)
        };
        let ignore = if ignore.is_empty() {
            self.ignore().unwrap_or_default()
        } else {
            ignore
        };
        (select, ignore)
    }

    fn with_manifest(mut self, search: &ManifestSearch<'_>) -> Result<Self> {
        let (select, ignore) = self.selectors(search.select, search.ignore);
        if self
            .workflow
            .as_ref()
            .is_some_and(|w| w.feature_engineering == Some(false) || w.declared())
            || !crate::rules::feature_engineering::RULES.iter().any(|r| {
                select.is_none_or(|s| s.iter().any(|v| matches_selector(r, v)))
                    && !ignore.iter().any(|v| matches_selector(r, v))
            })
        {
            return Ok(self);
        }
        for dir in search.start.ancestors() {
            if self.source_file.is_some() && !dir.starts_with(&self.project_root) {
                break;
            }
            let path = dir.join("feature-engineering.json");
            if !probe_config_file(&path)? {
                continue;
            }
            let manifest: Manifest = serde_json::from_slice(
                &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
            )
            .with_context(|| format!("invalid workflow manifest {}", path.display()))?;
            if manifest.target.trim().is_empty() || manifest.prediction_cutoff.trim().is_empty() {
                bail!("empty target or prediction_cutoff in {}", path.display());
            }
            let workflow = Arc::get_mut(self.workflow.get_or_insert_with(Arc::default))
                .expect("configuration is private during discovery");
            workflow.target = Some(manifest.target);
            workflow.prediction_cutoff = Some(manifest.prediction_cutoff);
            workflow.features = manifest.features;
            workflow.set_root(dir);
            workflow.feature_engineering = Some(true);
            break;
        }
        Ok(self)
    }

    /// Load configuration explicitly from `path` (`xpx.toml` or `pyproject.toml`).
    pub fn load_file(path: &Path) -> Result<Self> {
        Self::load_file_for(path, &[], &[])
    }

    pub fn load_file_for(path: &Path, select: &[String], ignore: &[String]) -> Result<Self> {
        let meta = fs::metadata(path)
            .with_context(|| format!("failed to read configuration file `{}`", path.display()))?;
        if !meta.is_file() {
            bail!("configuration path `{}` is not a file", path.display());
        }

        let cwd =
            std::env::current_dir().context("failed to determine current working directory")?;
        let raw_abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        let abs_path = resolve_existing_or_lexical(&raw_abs);
        let project_root = abs_path
            .parent()
            .map_or_else(|| cwd.clone(), Path::to_path_buf);

        let search = ManifestSearch {
            start: &project_root,
            select,
            ignore,
        };
        let mut config = if path
            .file_name()
            .is_some_and(|name| name == "pyproject.toml")
        {
            let content = fs::read_to_string(path).with_context(|| {
                format!("failed to read configuration file `{}`", path.display())
            })?;
            let file = Some(path.to_path_buf());
            let doc = parse_toml(&content, Some(path))?;
            Self::parse_pyproject_value(&doc, &project_root, file, Some(&search))?.ok_or_else(
                || {
                    anyhow::anyhow!(
                        "configuration file `{}` does not contain a `[tool.xpx]` table",
                        path.display()
                    )
                },
            )?
        } else {
            Self::load_xpx_file(path, &project_root, true, &search)?
        };
        config.auto_discover_pyproject_deps = true;
        Ok(config)
    }

    fn load_xpx_file(
        path: &Path,
        project_root: &Path,
        check_sibling: bool,
        search: &ManifestSearch<'_>,
    ) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read configuration file `{}`", path.display()))?;
        // A failed probe must not leave policy IDs interned.
        let sibling = project_root.join("pyproject.toml");
        let has_sibling = check_sibling && probe_config_file(&sibling)?;
        let raw = parse_toml(&content, Some(path))?;
        let file = Some(path.to_path_buf());
        let mut config = Self::from_raw(raw, None, project_root, file, Some(search))?;
        if has_sibling
            && let Ok(raw) = fs::read_to_string(&sibling)
            && let Ok(doc) = toml::from_str::<toml::Value>(&raw)
            && has_project_boundary(&doc)
        {
            config.apply_pyproject_doc(&doc, project_root);
        }
        Ok(config)
    }

    /// Parse top-level `xpx.toml` contents strictly.
    pub fn parse_xpx_toml(
        content: &str,
        project_root: &Path,
        source_file: Option<PathBuf>,
    ) -> Result<Self> {
        let raw = parse_toml(content, source_file.as_deref())?;
        Self::from_raw(raw, None, project_root, source_file, None)
    }

    /// Parse `pyproject.toml` contents, returning `Ok(None)` when no `[tool.xpx]` table is present.
    pub fn parse_pyproject_toml(
        content: &str,
        project_root: &Path,
        source_file: Option<PathBuf>,
    ) -> Result<Option<Self>> {
        let doc = parse_toml(content, source_file.as_deref())?;
        Self::parse_pyproject_value(&doc, project_root, source_file, None)
    }

    fn parse_pyproject_value(
        doc: &toml::Value,
        project_root: &Path,
        source_file: Option<PathBuf>,
        search: Option<&ManifestSearch<'_>>,
    ) -> Result<Option<Self>> {
        let pyproject: PyProject = doc
            .clone()
            .try_into()
            .map_err(|err| format_parse_error(source_file.as_deref(), &err))?;
        let Some(raw) = pyproject.tool.and_then(|tool| tool.xpx) else {
            return Ok(None);
        };
        let project_table = pyproject.project.as_ref().and_then(toml::Value::as_table);
        Self::from_raw(raw, project_table, project_root, source_file, search).map(Some)
    }

    fn apply_pyproject_doc(&mut self, doc: &toml::Value, dep_root: &Path) {
        let base = LibraryVersions::from_pyproject_doc(doc, dep_root, self.python_version)
            .unwrap_or_default();
        self.library_versions = Arc::new(LibraryVersions::merge(
            base,
            &self.library_version_overrides,
        ));
    }

    fn from_raw(
        raw: RawConfig,
        project_table: Option<&toml::Table>,
        project_root: &Path,
        source_file: Option<PathBuf>,
        search: Option<&ManifestSearch<'_>>,
    ) -> Result<Self> {
        let label = config_label(source_file.as_deref());
        validate_raw_config(&raw, &label)?;
        let python_version = raw
            .python_version
            .as_deref()
            .map(|v| parse_config_python_version(v, &label))
            .transpose()?;

        let python = raw
            .python
            .map(|p| validate_nonempty_path(&p, "python", &label))
            .transpose()?;

        let references = validate_references(raw.references, &label)?;
        let library_version_overrides =
            LibraryVersions::from_overrides(&raw.library_versions, &label)?;
        let project_root = resolve_existing_or_lexical(project_root);
        let canonical_project_root = canonicalize_if_nonempty(&project_root);
        let base_versions = project_table
            .and_then(|table| {
                LibraryVersions::from_pyproject_project(table, &project_root, python_version)
            })
            .unwrap_or_default();
        let library_versions = Arc::new(LibraryVersions::merge(
            base_versions,
            &library_version_overrides,
        ));

        let per_file_ignores = compile_per_file_ignores(&raw.per_file_ignores, &label)?;
        let excludes = compile_excludes(raw.exclude.as_deref(), &raw.extend_exclude, &label)?;
        let citation_paths = compile_reference_paths(
            &project_root,
            canonical_project_root.as_deref(),
            &references.citation_paths,
        );
        let name_paths = compile_reference_paths(
            &project_root,
            canonical_project_root.as_deref(),
            &references.name_paths,
        );
        let title_acronym_paths = compile_reference_paths(
            &project_root,
            canonical_project_root.as_deref(),
            &references.title_acronym_paths,
        );
        let surname_reference_paths = compile_reference_paths(
            &project_root,
            canonical_project_root.as_deref(),
            &references.surname_reference_paths,
        );

        let rules: BTreeMap<String, Severity> =
            raw.rules.into_iter().map(|(k, v)| (k, v.0)).collect();

        let mut config = Self {
            workflow: raw.workflow.map(|mut workflow| {
                workflow.set_root(&project_root);
                Arc::new(workflow)
            }),
            project_root,
            source_file,
            policies: None,
            select: raw.select,
            ignore: raw.ignore,
            per_file_ignores: raw.per_file_ignores,
            rules,
            fail_on: raw.fail_on.map(|v| v.0),
            min_severity: raw.min_severity.map(|v| v.0),
            unsafe_fixes: raw.unsafe_fixes,
            format: raw.format.map(|v| v.0),
            exclude: raw.exclude,
            extend_exclude: raw.extend_exclude,
            python_version,
            python,
            references,
            targets: crate::upgrade::Targets::default(),
            library_versions,
            library_version_overrides,
            auto_discover_pyproject_deps: false,
            fallback_deps_dir: None,
            compiled: Arc::new(CompiledMatchers {
                per_file_ignores,
                excludes,
                citation_paths,
                name_paths,
                title_acronym_paths,
                surname_reference_paths,
                canonical_project_root,
                collected_references: OnceLock::new(),
                pyproject_deps_cache: Mutex::new(FxHashMap::default()),
            }),
        };
        if let Some(search) = search {
            config = config.with_manifest(search)?;
        }
        // Intern policy metadata only after every fallible config check has passed.
        config.policies = Policies::compile(raw.policy, raw.canonical_apis, raw.architecture)
            .with_context(|| format!("invalid {label}"))?;
        Ok(config)
    }

    #[must_use]
    pub fn policy_rule(&self, id: &str) -> Option<&'static RuleMeta> {
        self.policies.as_ref()?.rules().find(|r| r.id == id)
    }

    pub fn architecture_warning(
        &self,
        rules: &RuleSet,
        mode: TypeCheckMode,
    ) -> Option<&'static str> {
        let architecture = self.policies.as_ref()?.architecture.as_ref()?;
        if !architecture.rules().any(|rule| rules.is_enabled(rule)) {
            return None;
        }
        if !cfg!(feature = "typed") {
            Some("Skipping [architecture]: import contracts require xpx-typed.")
        } else if mode == TypeCheckMode::Off {
            Some("Skipping [architecture]: --type-check off disables import contracts.")
        } else {
            None
        }
    }

    pub fn rule_set(
        &self,
        select: Option<&[String]>,
        ignore: &[String],
        mode: TypeCheckMode,
    ) -> Result<RuleSet> {
        match &self.policies {
            Some(policies) => {
                let mut rules = RuleSet::with_policies(select, ignore, mode, policies.rules())?;
                policies.enable_architecture(&mut rules);
                Ok(rules)
            }
            None => RuleSet::from_optional_selectors_with_mode(select, ignore, mode),
        }
    }

    pub fn policy_test_path(&self, path: &Path) -> Result<PathBuf> {
        let cwd;
        let root = if self.project_root.as_os_str().is_empty() {
            cwd = std::env::current_dir()?;
            cwd.as_path()
        } else {
            &self.project_root
        };
        let candidate = root.join(path);
        let fallback;
        let canonical_root = if let Some(root) = self.compiled.canonical_project_root.as_deref() {
            root
        } else {
            fallback = crate::diagnostic::canonicalize_existing_ancestor(root)
                .context("cannot resolve the project root")?;
            fallback.as_path()
        };
        if path.file_name().is_none()
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            || crate::diagnostic::canonicalize_existing_ancestor(&candidate)
                .is_none_or(|resolved| !resolved.starts_with(canonical_root))
        {
            bail!("--path must name a project-relative file inside the project root");
        }
        Ok(candidate)
    }

    pub(crate) fn relative_path(&self, path: &Path) -> Option<PathBuf> {
        project_relative_path(
            &self.project_root,
            self.compiled.canonical_project_root.as_deref(),
            path,
        )
    }

    #[must_use]
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    #[must_use]
    pub fn source_file(&self) -> Option<&Path> {
        self.source_file.as_deref()
    }

    #[must_use]
    pub fn select(&self) -> Option<&[String]> {
        self.select.as_deref()
    }

    #[must_use]
    pub fn ignore(&self) -> Option<&[String]> {
        self.ignore.as_deref()
    }

    #[must_use]
    pub fn per_file_ignores(&self) -> &BTreeMap<String, Vec<String>> {
        &self.per_file_ignores
    }

    #[must_use]
    pub fn rules(&self) -> &BTreeMap<String, Severity> {
        &self.rules
    }

    #[must_use]
    pub const fn fail_on(&self) -> Option<FailOn> {
        self.fail_on
    }

    #[must_use]
    pub const fn min_severity(&self) -> Option<Severity> {
        self.min_severity
    }

    #[must_use]
    pub const fn unsafe_fixes(&self) -> Option<bool> {
        self.unsafe_fixes
    }

    #[must_use]
    pub const fn format(&self) -> Option<OutputFormat> {
        self.format
    }

    #[must_use]
    pub fn exclude(&self) -> Option<&[String]> {
        self.exclude.as_deref()
    }

    #[must_use]
    pub fn extend_exclude(&self) -> &[String] {
        &self.extend_exclude
    }

    #[must_use]
    pub const fn python_version(&self) -> Option<PythonVersion> {
        self.python_version
    }

    /// Return a copy of this configuration with `python_version` overridden (e.g. from CLI
    /// `--python-version`), refreshing fallback project floors so environment markers evaluate
    /// against the effective version without affecting cloned configurations sharing the cache.
    #[must_use]
    pub fn with_python_version(mut self, version: PythonVersion) -> Self {
        if self.python_version == Some(version) {
            return self;
        }
        self.python_version = Some(version);
        if self.auto_discover_pyproject_deps {
            let dir = self
                .fallback_deps_dir
                .as_deref()
                .unwrap_or(&self.project_root);
            self.library_versions = self.resolve_floors_in_dir(dir);
        }
        self
    }

    #[must_use]
    pub fn python(&self) -> Option<&Path> {
        self.python.as_deref()
    }

    /// Resolve the configured interpreter relative to the project, preserving
    /// symlinks so a virtual environment keeps its own site-packages.
    #[must_use]
    pub fn resolved_python(&self) -> Option<PathBuf> {
        self.python().map(|path| self.project_root().join(path))
    }

    #[must_use]
    pub fn references(&self) -> &ReferencesConfig {
        &self.references
    }

    #[must_use]
    pub fn library_versions(&self) -> &LibraryVersions {
        &self.library_versions
    }

    /// Resolve the effective [`LibraryVersions`] for `path`.
    ///
    /// For filesystem-discovered configurations (`discover` / `load_file`), resolves automatic
    /// `[project].dependencies` from `path`'s nearest Python project boundary (`pyproject.toml`
    /// with `[project]` / `[tool.poetry]` / `[build-system]`, an unreadable or malformed
    /// `pyproject.toml`, or a legacy `setup.cfg` / `setup.py`)—cached per directory—so a root
    /// `pyproject.toml` never leaks higher version floors into nested subpackages, while explicit
    /// `[library-versions]` overrides still apply.
    #[must_use]
    pub fn library_versions_for_path(&self, path: &Path) -> Arc<LibraryVersions> {
        if !self.auto_discover_pyproject_deps {
            return Arc::clone(&self.library_versions);
        }
        let Some(file_dir) = resolve_existing_parent_dir(path) else {
            return Arc::clone(&self.library_versions);
        };
        self.resolve_floors_in_dir(&file_dir)
    }

    fn resolve_floors_in_dir(&self, file_dir: &Path) -> Arc<LibraryVersions> {
        let cache_key = (file_dir.to_path_buf(), self.python_version);
        if let Ok(cache) = self.compiled.pyproject_deps_cache.lock()
            && let Some(cached) = cache.get(&cache_key)
        {
            return Arc::clone(cached);
        }

        let mut resolved: Option<Arc<LibraryVersions>> = None;
        for dir in file_dir.ancestors() {
            let pyproject = dir.join("pyproject.toml");
            if fs::symlink_metadata(&pyproject).is_ok() {
                match fs::read_to_string(&pyproject)
                    .ok()
                    .and_then(|raw| toml::from_str::<toml::Value>(&raw).ok())
                {
                    Some(doc) if has_project_boundary(&doc) => {
                        let base =
                            LibraryVersions::from_pyproject_doc(&doc, dir, self.python_version)
                                .unwrap_or_default();
                        resolved = Some(Arc::new(LibraryVersions::merge(
                            base,
                            &self.library_version_overrides,
                        )));
                        break;
                    }
                    Some(_) => {}
                    None => {
                        // Unreadable or malformed nested `pyproject.toml`: stop upward
                        // inheritance rather than leaking a parent project's floors.
                        resolved = Some(Arc::new(LibraryVersions::merge(
                            LibraryVersions::default(),
                            &self.library_version_overrides,
                        )));
                        break;
                    }
                }
            }
            if fs::symlink_metadata(dir.join("setup.cfg")).is_ok()
                || fs::symlink_metadata(dir.join("setup.py")).is_ok()
            {
                resolved = Some(Arc::new(LibraryVersions::merge(
                    LibraryVersions::default(),
                    &self.library_version_overrides,
                )));
                break;
            }
        }

        let effective = resolved.unwrap_or_else(|| {
            Arc::new(LibraryVersions::merge(
                LibraryVersions::default(),
                &self.library_version_overrides,
            ))
        });

        if let Ok(mut cache) = self.compiled.pyproject_deps_cache.lock() {
            cache.insert(cache_key, Arc::clone(&effective));
        }
        effective
    }

    /// Resolve the effective severity for `rule`, applying `[rules]` overrides with deterministic
    /// specificity (`<pack>/<name>` > `<name>` > `<pack>`).
    #[inline]
    #[must_use]
    pub fn effective_severity(&self, rule: &RuleMeta, default_severity: Severity) -> Severity {
        if self.rules.is_empty() {
            return default_severity;
        }
        self.rules
            .get(rule.id)
            .or_else(|| self.rules.get(rule.name))
            .or_else(|| self.rules.get(rule.pack.as_str()))
            .copied()
            .unwrap_or(default_severity)
    }

    /// Return the effective [`RuleSet`] for `path`, applying any matching `per-file-ignores`.
    /// Borrows `base` when neither workflow settings nor per-file ignores change it.
    #[must_use]
    pub fn rule_set_for_path<'a>(&self, base: &'a RuleSet, path: &Path) -> Cow<'a, RuleSet> {
        let base = self
            .workflow
            .as_ref()
            .and_then(|w| base.with_workflow(w.packs()))
            .map_or(Cow::Borrowed(base), Cow::Owned);
        if self.compiled.per_file_ignores.is_empty() {
            return base;
        }

        let rel = self.relative_path(path);
        let rel_slash = rel.as_deref().map(path_to_slash_str);
        let file_name = path.file_name().and_then(|n| n.to_str());

        let mut ignored: Vec<&str> = Vec::new();
        for entry in &self.compiled.per_file_ignores {
            let matched = if entry.match_basename {
                file_name.is_some_and(|name| entry.matcher.is_match(name))
                    || rel_slash
                        .as_deref()
                        .is_some_and(|rel_str| entry.matcher.is_match(rel_str))
            } else {
                rel_slash
                    .as_deref()
                    .is_some_and(|rel_str| entry.matcher.is_match(rel_str))
            };
            if matched {
                ignored.extend(entry.selectors.iter().map(String::as_str));
            }
        }

        if ignored.is_empty() {
            base
        } else {
            Cow::Owned(base.without_selectors_and_policies(
                &ignored,
                self.policies.iter().flat_map(|p| p.rules()),
            ))
        }
    }

    /// Returns `true` when `path` falls under one of `[references].citation-paths`.
    /// Always returns `false` when `citation-paths` is empty.
    #[must_use]
    pub fn matches_citation_path(&self, path: &Path) -> bool {
        if self.compiled.citation_paths.is_empty() {
            return false;
        }
        self.matches_reference_paths(&self.compiled.citation_paths, path)
    }

    /// Returns `true` when `path` should be checked by `python/source-derived-name`.
    /// When `name-paths` is empty, checks files inside `project_root` (or all files when
    /// `project_root` is empty).
    #[must_use]
    pub fn matches_name_path(&self, path: &Path) -> bool {
        if self.compiled.name_paths.is_empty() {
            if self.project_root.as_os_str().is_empty() {
                return true;
            }
            return project_relative_path(
                &self.project_root,
                self.compiled.canonical_project_root.as_deref(),
                path,
            )
            .is_some();
        }
        self.matches_reference_paths(&self.compiled.name_paths, path)
    }

    /// Lazily collect and cache project-wide source words configured under `[references]`.
    #[must_use]
    pub fn collected_references(&self) -> &CollectedReferences {
        self.compiled.collected_references.get_or_init(|| {
            collect_references_with_sources(
                &self.project_root,
                &self.references,
                self,
                &FxHashMap::default(),
            )
        })
    }

    /// Return project-wide source words for checking `path` with an already-parsed `module`.
    /// On-disk references are cached deterministically without mutating the shared cache:
    /// - For an unchanged on-disk corpus file, returns the cached snapshot in O(1) without
    ///   re-traversing `module` or cloning.
    /// - For a modified in-memory buffer of an on-disk corpus file, replaces that file's
    ///   contribution locally (preserving words supplied by other files or explicit config).
    /// - For an on-disk file outside the collected corpus (including excluded/gitignored files),
    ///   returns the cached snapshot untouched.
    /// - For a nonexistent virtual path matching unexcluded reference paths, merges any newly
    ///   extracted words locally without mutating the shared cache.
    pub(crate) fn collected_references_for_module<'a>(
        &'a self,
        path: &Path,
        source: &str,
        module: &ModModule,
    ) -> Cow<'a, CollectedReferences> {
        let base = self.collected_references();
        if !self.has_docstring_reference_paths() {
            return Cow::Borrowed(base);
        }
        let canon = crate::references::canonical_or_lexical(path);
        if let Some(contrib) = base.file_contribution(&canon) {
            if contrib.matches_source(source) {
                return Cow::Borrowed(base);
            }
            return base
                .with_replaced_file_module(contrib, module)
                .map_or(Cow::Borrowed(base), Cow::Owned);
        }
        if path.exists() {
            return Cow::Borrowed(base);
        }
        let flags = ReferenceExtractFlags {
            acronyms: self
                .matches_unexcluded_reference_paths(&self.compiled.title_acronym_paths, path),
            surnames: self
                .matches_unexcluded_reference_paths(&self.compiled.surname_reference_paths, path),
        };
        if !flags.acronyms && !flags.surnames {
            return Cow::Borrowed(base);
        }
        base.merged_with_virtual_module(module, flags)
            .map_or(Cow::Borrowed(base), Cow::Owned)
    }

    pub(crate) fn init_references_with_sources_map(
        &self,
        files_map: &BTreeMap<PathBuf, ReferenceExtractFlags>,
        pre_read: &FxHashMap<PathBuf, &str>,
    ) {
        if self.is_references_initialized() {
            return;
        }
        let mode = if rayon::current_thread_index().is_some() {
            CollectionMode::Serial
        } else {
            CollectionMode::Parallel
        };
        let refs = collect_references_with_sources_map(
            &self.project_root,
            &self.references,
            Some(files_map),
            pre_read,
            mode,
        );
        let _ = self.compiled.collected_references.set(refs);
    }

    #[must_use]
    pub(crate) fn has_source_reference_config(&self) -> bool {
        !self.references.banned_words.is_empty()
            || self.references.surname_directory.is_some()
            || !self.references.title_acronym_paths.is_empty()
            || !self.references.surname_reference_paths.is_empty()
    }

    #[must_use]
    pub(crate) fn has_docstring_reference_paths(&self) -> bool {
        !self.references.title_acronym_paths.is_empty()
            || !self.references.surname_reference_paths.is_empty()
    }

    #[must_use]
    pub fn has_filesystem_reference_config(&self) -> bool {
        self.has_docstring_reference_paths() || self.references.surname_directory.is_some()
    }

    #[must_use]
    pub(crate) fn is_references_initialized(&self) -> bool {
        self.compiled.collected_references.get().is_some()
    }

    #[must_use]
    pub(crate) fn with_fresh_references(&self) -> Self {
        let mut cloned = self.clone();
        cloned.compiled = Arc::new(CompiledMatchers {
            per_file_ignores: self.compiled.per_file_ignores.clone(),
            excludes: self.compiled.excludes.clone(),
            citation_paths: self.compiled.citation_paths.clone(),
            name_paths: self.compiled.name_paths.clone(),
            title_acronym_paths: self.compiled.title_acronym_paths.clone(),
            surname_reference_paths: self.compiled.surname_reference_paths.clone(),
            canonical_project_root: self.compiled.canonical_project_root.clone(),
            collected_references: OnceLock::new(),
            pyproject_deps_cache: Mutex::new(FxHashMap::default()),
        });
        cloned
    }

    #[must_use]
    pub(crate) fn reference_python_files_map(&self) -> BTreeMap<PathBuf, ReferenceExtractFlags> {
        reference_python_files_map(&self.project_root, &self.references, self)
    }

    fn matches_reference_paths(&self, entries: &[ResolvedReferencePath], path: &Path) -> bool {
        let candidate_lexical = resolve_candidate_lexical(&self.project_root, path);
        for entry in entries {
            if lexical_starts_with(&candidate_lexical, &entry.lexical)
                || entry
                    .canonical
                    .as_ref()
                    .is_some_and(|canon| lexical_starts_with(&candidate_lexical, canon))
            {
                return true;
            }
        }

        let Ok(candidate_canonical) = fs::canonicalize(path) else {
            return false;
        };
        entries.iter().any(|entry| {
            entry
                .canonical
                .as_ref()
                .is_some_and(|canon| candidate_canonical.starts_with(canon))
        })
    }

    fn matches_unexcluded_reference_paths(
        &self,
        entries: &[ResolvedReferencePath],
        path: &Path,
    ) -> bool {
        let candidate_lexical = resolve_candidate_lexical(&self.project_root, path);
        for entry in entries {
            let matched_root = if lexical_starts_with(&candidate_lexical, &entry.lexical) {
                Some(entry.lexical.as_path())
            } else {
                entry
                    .canonical
                    .as_deref()
                    .filter(|canon| lexical_starts_with(&candidate_lexical, canon))
            };
            if let Some(root) = matched_root {
                let walk_root = if root.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    root
                };
                if candidate_lexical == root
                    || !self.is_excluded_entry(&candidate_lexical, walk_root, false)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Returns `true` if `path` (visited under `walk_root`) matches `exclude` or `extend-exclude`.
    #[must_use]
    pub fn is_excluded(&self, path: &Path, walk_root: &Path) -> bool {
        self.is_excluded_entry(path, walk_root, path.is_dir())
    }

    /// Returns `true` if a walk entry at `path` (with known `is_dir`) matches `exclude` or `extend-exclude`.
    #[must_use]
    pub fn is_excluded_entry(&self, path: &Path, walk_root: &Path, is_dir: bool) -> bool {
        if self.compiled.excludes.is_empty() {
            return false;
        }
        let Some((rel, skip_components, scope)) = exclude_relative_path(
            &self.project_root,
            self.compiled.canonical_project_root.as_deref(),
            path,
            walk_root,
        ) else {
            return false;
        };
        matches_exclude_entries(
            &self.compiled.excludes,
            &rel,
            skip_components,
            scope,
            is_dir,
        )
    }
}

fn resolve_existing_parent_dir(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || path.as_os_str() == "-" {
        return None;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    // Follow symlinks to the physical target so an explicit symlink inside a modern project
    // pointing to a file in a legacy project resolves the target file's own project boundary.
    let physical = fs::canonicalize(&abs).unwrap_or_else(|_| resolve_existing_or_lexical(&abs));
    let parent = physical.parent()?.to_path_buf();
    parent.is_dir().then_some(parent)
}

fn config_label(source_file: Option<&Path>) -> String {
    source_file.map_or_else(
        || "configuration".to_string(),
        |path| format!("configuration file `{}`", path.display()),
    )
}

fn parse_toml<T: de::DeserializeOwned>(content: &str, path: Option<&Path>) -> Result<T> {
    toml::from_str(content).map_err(|err| format_parse_error(path, &err))
}

fn format_parse_error(source_file: Option<&Path>, err: &toml::de::Error) -> anyhow::Error {
    anyhow::anyhow!("failed to parse {}: {err}", config_label(source_file))
}

fn validate_raw_config(raw: &RawConfig, label: &str) -> Result<()> {
    if let Some(architecture) = &raw.architecture {
        architecture
            .validate()
            .with_context(|| format!("invalid {label}"))?;
        for rule in architecture.rules() {
            if raw
                .policy
                .iter()
                .any(|p| Some(p.id.as_str()) == rule.id.strip_prefix("policy/"))
            {
                bail!("invalid {label}: duplicate policy `{}`", rule.id);
            }
        }
    }
    let validate = |selector: &str, field: &str| -> Result<()> {
        if !is_known_selector(selector)
            && !raw
                .architecture
                .iter()
                .flat_map(Architecture::rules)
                .any(|rule| rule.id == selector)
            && !selector
                .strip_prefix("policy/")
                .is_some_and(|id| raw.policy.iter().any(|p| p.id == id))
        {
            bail!("invalid {label}: unknown rule or pack selector `{selector}` in `{field}`");
        }
        Ok(())
    };
    for (field, selectors) in [("select", &raw.select), ("ignore", &raw.ignore)] {
        for selector in selectors.iter().flatten() {
            validate(selector, field)?;
        }
    }
    for (pattern, selectors) in &raw.per_file_ignores {
        let field = format!("per-file-ignores.\"{pattern}\"");
        for selector in selectors {
            validate(selector, &field)?;
        }
    }
    for selector in raw.rules.keys() {
        validate(selector, "rules")?;
    }
    if let (Some(Named(fail_on)), Some(Named(min_severity))) = (raw.fail_on, raw.min_severity)
        && let Some(threshold) = fail_on.threshold()
        && !threshold.meets(min_severity)
    {
        bail!(
            "invalid {label}: `fail-on = \"{}\"` cannot be less severe than `min-severity = \"{}\"`",
            fail_on.as_str(),
            min_severity.as_str(),
        );
    }
    Ok(())
}

/// Parse and validate a `major.minor` Python version string (e.g. `"3.12"`).
pub fn parse_python_version(raw: &str) -> Result<PythonVersion> {
    let trimmed = raw.trim();
    let Some((major_s, minor_s)) = trimmed.split_once('.') else {
        bail!("invalid `python-version` `{raw}`: expected `major.minor` (e.g. `3.12`)");
    };
    if major_s.is_empty()
        || minor_s.is_empty()
        || !major_s.bytes().all(|b| b.is_ascii_digit())
        || !minor_s.bytes().all(|b| b.is_ascii_digit())
    {
        bail!("invalid `python-version` `{raw}`: expected `major.minor` (e.g. `3.12`)");
    }
    let version: PythonVersion = trimmed
        .parse()
        .map_err(|err| anyhow::anyhow!("invalid `python-version` `{raw}`: {err}"))?;
    if version < PythonVersion::lowest() || version > PythonVersion::latest() {
        bail!(
            "unsupported `python-version` `{version}`: expected {} through {}",
            PythonVersion::lowest(),
            PythonVersion::latest()
        );
    }
    Ok(version)
}

fn parse_config_python_version(raw: &str, label: &str) -> Result<PythonVersion> {
    parse_python_version(raw).map_err(|err| anyhow::anyhow!("invalid {label}: {err}"))
}

fn validate_nonempty_path(raw: &str, field: &str, label: &str) -> Result<PathBuf> {
    if raw.trim().is_empty() {
        bail!("invalid {label}: `{field}` cannot contain empty paths");
    }
    Ok(PathBuf::from(raw))
}

fn validate_nonempty_word(raw: &str, field: &str, label: &str) -> Result<String> {
    if raw.trim().is_empty() {
        bail!("invalid {label}: `{field}` cannot contain empty entries");
    }
    Ok(raw.to_string())
}

fn validate_banned_word(raw: &str, label: &str) -> Result<String> {
    let word = validate_nonempty_word(raw, "references.banned-words", label)?;
    if normalize_banned_word(&word).is_empty() {
        bail!(
            "invalid {label}: `references.banned-words` entry `{raw}` must contain at least one alphanumeric character"
        );
    }
    Ok(word)
}

fn validate_references(raw: RawReferencesConfig, label: &str) -> Result<ReferencesConfig> {
    let validate_paths = |items: Vec<String>, field: &str| -> Result<Vec<PathBuf>> {
        items
            .iter()
            .map(|item| validate_nonempty_path(item, field, label))
            .collect()
    };
    let validate_words = |items: Vec<String>, field: &str| -> Result<Vec<String>> {
        items
            .iter()
            .map(|item| validate_nonempty_word(item, field, label))
            .collect()
    };

    Ok(ReferencesConfig {
        citation_paths: validate_paths(raw.citation_paths, "references.citation-paths")?,
        name_paths: validate_paths(raw.name_paths, "references.name-paths")?,
        surname_reference_paths: validate_paths(
            raw.surname_reference_paths,
            "references.surname-reference-paths",
        )?,
        title_acronym_paths: validate_paths(
            raw.title_acronym_paths,
            "references.title-acronym-paths",
        )?,
        banned_words: raw
            .banned_words
            .iter()
            .map(|item| validate_banned_word(item, label))
            .collect::<Result<Vec<_>>>()?,
        surname_directory: raw
            .surname_directory
            .as_deref()
            .map(|s| validate_nonempty_path(s, "references.surname-directory", label))
            .transpose()?,
        allowed_names: validate_words(raw.allowed_names, "references.allowed-names")?,
    })
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub(crate) fn normalize_glob_pattern(
    raw: &str,
    field: &str,
    label: &str,
    expand_trailing_slash: bool,
) -> Result<(String, bool)> {
    #[cfg(windows)]
    let normalized_sep = raw.replace('\\', "/");
    #[cfg(windows)]
    let mut s = normalized_sep.as_str();
    #[cfg(not(windows))]
    let mut s = raw;

    if s.starts_with('!') {
        bail!("invalid {label}: negation glob pattern `{raw}` is not supported in `{field}`");
    }
    if s.starts_with('/') || Path::new(raw).is_absolute() || has_windows_drive_prefix(s) {
        bail!(
            "invalid {label}: absolute glob pattern `{raw}` is not supported in `{field}` (use a project-relative pattern)"
        );
    }

    let mut anchored = false;
    while let Some(stripped) = s.strip_prefix("./") {
        anchored = true;
        s = stripped;
    }
    if s.starts_with('/') {
        bail!(
            "invalid {label}: invalid glob pattern `{raw}` in `{field}` (unexpected `/` after `./`)"
        );
    }

    let pattern = if expand_trailing_slash {
        if let Some(dir) = s.strip_suffix('/') {
            let trimmed = dir.trim_end_matches('/');
            if trimmed.is_empty() {
                bail!("invalid {label}: empty glob pattern in `{field}`");
            }
            format!("{trimmed}/**")
        } else {
            s.to_string()
        }
    } else {
        s.trim_end_matches('/').to_string()
    };

    if pattern.is_empty() {
        bail!("invalid {label}: empty glob pattern in `{field}`");
    }
    Ok((pattern, anchored))
}

fn compile_single_glob(pattern: &str, raw: &str, field: &str, label: &str) -> Result<GlobSet> {
    let glob = GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map_err(|err| {
            anyhow::anyhow!("invalid {label}: invalid glob pattern `{raw}` in `{field}`: {err}")
        })?;
    let mut builder = GlobSetBuilder::new();
    builder.add(glob);
    builder.build().map_err(|err| {
        anyhow::anyhow!(
            "invalid {label}: failed to compile glob pattern `{raw}` in `{field}`: {err}"
        )
    })
}

fn compile_per_file_ignores(
    entries: &BTreeMap<String, Vec<String>>,
    label: &str,
) -> Result<Vec<CompiledPerFileIgnore>> {
    let mut compiled = Vec::with_capacity(entries.len());
    for (pattern, selectors) in entries {
        let (normalized, anchored) =
            normalize_glob_pattern(pattern, "per-file-ignores", label, true)?;
        let match_basename = !anchored && !normalized.contains('/');
        let matcher = compile_single_glob(&normalized, pattern, "per-file-ignores", label)?;
        compiled.push(CompiledPerFileIgnore {
            matcher,
            match_basename,
            selectors: selectors.clone(),
        });
    }
    Ok(compiled)
}

fn compile_exclude_pattern(
    pattern: &str,
    field: &str,
    label: &str,
) -> Result<CompiledExcludeEntry> {
    let had_trailing_slash = pattern.ends_with('/') || (cfg!(windows) && pattern.ends_with('\\'));
    let (normalized, anchored) = normalize_glob_pattern(pattern, field, label, false)?;
    let match_full_prefix = anchored || normalized.contains('/');
    let directory = normalized.trim_end_matches("/**");
    let dir_only = had_trailing_slash || directory.len() < normalized.len();
    if directory.is_empty() {
        bail!("invalid {label}: empty glob pattern in `{field}`");
    }
    let matcher = compile_single_glob(directory, pattern, field, label)?;
    Ok(CompiledExcludeEntry {
        matcher,
        match_full_prefix,
        dir_only,
    })
}

fn compile_default_excludes() -> Vec<CompiledExcludeEntry> {
    DEFAULT_EXCLUDES
        .iter()
        .filter_map(|pattern| compile_exclude_pattern(pattern, "exclude", "defaults").ok())
        .collect()
}

fn compile_excludes(
    exclude: Option<&[String]>,
    extend_exclude: &[String],
    label: &str,
) -> Result<Vec<CompiledExcludeEntry>> {
    let mut compiled = Vec::new();
    if let Some(custom) = exclude {
        for pattern in custom {
            compiled.push(compile_exclude_pattern(pattern, "exclude", label)?);
        }
    } else {
        compiled.extend(compile_default_excludes());
    }
    for pattern in extend_exclude {
        compiled.push(compile_exclude_pattern(pattern, "extend-exclude", label)?);
    }
    Ok(compiled)
}

fn compile_reference_paths(
    project_root: &Path,
    canonical_project_root: Option<&Path>,
    paths: &[PathBuf],
) -> Vec<ResolvedReferencePath> {
    paths
        .iter()
        .map(|entry| {
            let joined = if entry.is_absolute() {
                entry.clone()
            } else {
                project_root.join(entry)
            };
            let lexical = resolve_existing_or_lexical(&joined);
            let canonical = fs::canonicalize(&joined).ok().or_else(|| {
                if entry.is_relative() {
                    canonical_project_root
                        .map(|root| resolve_existing_or_lexical(&root.join(entry)))
                } else {
                    None
                }
            });
            ResolvedReferencePath { lexical, canonical }
        })
        .collect()
}

fn probe_config_file(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if fs::symlink_metadata(path).is_ok() {
                bail!(
                    "configuration file `{}` is a broken symlink",
                    path.display()
                );
            }
            Ok(false)
        }
        Err(err) => Err(err)
            .with_context(|| format!("failed to inspect configuration file `{}`", path.display())),
    }
}

fn discovery_start_dir(paths: &[PathBuf], cwd: &Path) -> PathBuf {
    let mut existing_dirs = Vec::new();
    let mut fallback_dirs = Vec::new();

    for path in paths {
        if path.as_os_str() == "-" {
            continue;
        }
        let raw_abs = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        };
        match fs::metadata(&raw_abs) {
            Ok(meta) if meta.is_dir() => existing_dirs.push(resolve_existing_or_lexical(&raw_abs)),
            Ok(_) => {
                let resolved = resolve_existing_or_lexical(&raw_abs);
                if let Some(parent) = resolved.parent() {
                    existing_dirs.push(parent.to_path_buf());
                }
            }
            Err(_) => {
                let resolved = resolve_existing_or_lexical(&raw_abs);
                if let Some(ancestor) = resolved.ancestors().find(|a| a.is_dir()) {
                    fallback_dirs.push(ancestor.to_path_buf());
                }
            }
        }
    }

    let chosen = if !existing_dirs.is_empty() {
        &existing_dirs
    } else if !fallback_dirs.is_empty() {
        &fallback_dirs
    } else {
        return normalize_lexical(cwd);
    };

    common_ancestor(chosen).unwrap_or_else(|| normalize_lexical(cwd))
}

fn common_ancestor(dirs: &[PathBuf]) -> Option<PathBuf> {
    let first = dirs.first()?;
    let mut prefix: Vec<Component<'_>> = first.components().collect();
    for dir in &dirs[1..] {
        let mut matched = 0usize;
        for (a, b) in prefix.iter().zip(dir.components()) {
            if *a == b {
                matched += 1;
            } else {
                break;
            }
        }
        prefix.truncate(matched);
    }
    if prefix.is_empty() {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in prefix {
        out.push(comp.as_os_str());
    }
    Some(out)
}

fn canonicalize_if_nonempty(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        None
    } else {
        fs::canonicalize(path).ok()
    }
}

/// Resolve `path` via the filesystem only through its last `..` component (preserving symlink
/// semantics for `..` without dereferencing trailing symlinks), falling back to lexical
/// normalization for virtual or nonexistent paths.
pub(crate) fn resolve_existing_or_lexical(path: &Path) -> PathBuf {
    let components: Vec<Component<'_>> = path.components().collect();
    let Some(last_parent_idx) = components
        .iter()
        .rposition(|comp| matches!(comp, Component::ParentDir))
    else {
        return normalize_lexical(path);
    };

    let mut prefix = PathBuf::new();
    for comp in &components[..=last_parent_idx] {
        prefix.push(comp.as_os_str());
    }
    if let Ok(mut resolved) = fs::canonicalize(&prefix) {
        for comp in &components[last_parent_idx + 1..] {
            if !matches!(comp, Component::CurDir) {
                resolved.push(comp.as_os_str());
            }
        }
        return resolved;
    }
    normalize_lexical(path)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut has_root = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => {
                has_root = true;
                out.push(comp.as_os_str());
            }
            Component::CurDir => {}
            Component::Normal(part) => out.push(part),
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !has_root {
                    out.push(comp.as_os_str());
                }
            }
        }
    }
    out
}

fn normal_component_count(path: &Path) -> usize {
    path.components()
        .filter(|comp| matches!(comp, Component::Normal(_)))
        .count()
}

fn path_to_slash_str(path: &Path) -> String {
    let mut out = String::new();
    for comp in path.components() {
        if let Component::Normal(part) = comp {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(&part.to_string_lossy());
        }
    }
    out
}

fn resolve_candidate_lexical(project_root: &Path, path: &Path) -> PathBuf {
    if project_root.is_absolute()
        && path.is_relative()
        && let Ok(cwd) = std::env::current_dir()
    {
        return resolve_existing_or_lexical(&cwd.join(path));
    }
    resolve_existing_or_lexical(path)
}

fn lexical_starts_with(candidate: &Path, prefix: &Path) -> bool {
    if prefix.as_os_str().is_empty() {
        return candidate.is_relative()
            && !matches!(candidate.components().next(), Some(Component::ParentDir));
    }
    candidate.starts_with(prefix)
}

fn project_relative_path(
    project_root: &Path,
    canonical_project_root: Option<&Path>,
    path: &Path,
) -> Option<PathBuf> {
    let norm_path = resolve_existing_or_lexical(path);
    if project_root.as_os_str().is_empty() {
        return (norm_path.is_relative()
            && !matches!(norm_path.components().next(), Some(Component::ParentDir)))
        .then_some(norm_path);
    }

    if let Ok(rel) = norm_path.strip_prefix(project_root) {
        return Some(rel.to_path_buf());
    }

    if let Some(canon_root) = canonical_project_root
        && let Ok(rel) = norm_path.strip_prefix(canon_root)
    {
        return Some(rel.to_path_buf());
    }

    if project_root.is_absolute()
        && norm_path.is_relative()
        && let Ok(cwd) = std::env::current_dir()
    {
        let abs = resolve_existing_or_lexical(&cwd.join(path));
        if let Ok(rel) = abs.strip_prefix(project_root) {
            return Some(rel.to_path_buf());
        }
        if let Some(canon_root) = canonical_project_root
            && let Ok(rel) = abs.strip_prefix(canon_root)
        {
            return Some(rel.to_path_buf());
        }
    }

    if let Some(canon_root) = canonical_project_root {
        let canon_path = fs::canonicalize(path).ok().or_else(|| {
            let parent = path.parent()?;
            let name = path.file_name()?;
            Some(fs::canonicalize(parent).ok()?.join(name))
        });
        if let Some(canon) = canon_path
            && let Ok(rel) = canon.strip_prefix(canon_root)
        {
            return Some(rel.to_path_buf());
        }
    }

    None
}

fn exclude_relative_path(
    project_root: &Path,
    canonical_project_root: Option<&Path>,
    path: &Path,
    walk_root: &Path,
) -> Option<(PathBuf, usize, ExcludeScope)> {
    if !project_root.as_os_str().is_empty()
        && let Some(rel) = project_relative_path(project_root, canonical_project_root, path)
    {
        if rel.as_os_str().is_empty() {
            return None;
        }
        let skip = project_relative_path(project_root, canonical_project_root, walk_root)
            .map_or(0, |walk_rel| normal_component_count(&walk_rel));
        return Some((rel, skip, ExcludeScope::ProjectRelative));
    }
    let norm_path = resolve_existing_or_lexical(path);
    let norm_walk = resolve_existing_or_lexical(walk_root);
    let rel = norm_path.strip_prefix(&norm_walk).ok()?;
    let scope = if project_root.as_os_str().is_empty() {
        ExcludeScope::ProjectRelative
    } else {
        ExcludeScope::BasenameOnly
    };
    (!rel.as_os_str().is_empty()).then(|| (rel.to_path_buf(), 0, scope))
}

fn matches_exclude_entries(
    entries: &[CompiledExcludeEntry],
    rel_path: &Path,
    skip_components: usize,
    scope: ExcludeScope,
    is_dir: bool,
) -> bool {
    let last_idx = normal_component_count(rel_path).saturating_sub(1);
    let mut prefix = String::new();
    let mut comp_idx = 0usize;
    for comp in rel_path.components() {
        let Component::Normal(part) = comp else {
            continue;
        };
        let part_str = part.to_string_lossy();
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(&part_str);

        if comp_idx >= skip_components {
            for entry in entries {
                if entry.dir_only && comp_idx == last_idx && !is_dir {
                    continue;
                }
                let matched = if entry.match_full_prefix {
                    matches!(scope, ExcludeScope::ProjectRelative)
                        && entry.matcher.is_match(&prefix)
                } else {
                    entry.matcher.is_match(part_str.as_ref())
                };
                if matched {
                    return true;
                }
            }
        }
        comp_idx += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_xpx_toml_keys() {
        let raw = r#"
select = ["pandas", "numpy"]
ignore = ["pandas/plot-kind-argument"]
fail-on = "warning"
min-severity = "info"
unsafe-fixes = true
format = "compact"
exclude = ["vendor"]
extend-exclude = ["scratch/**"]
python-version = "3.12"
python = ".venv/bin/python"

[per-file-ignores]
"tests/**" = ["python/hasattr-probe"]
"__init__.py" = ["python/import-alias"]

[rules]
"python" = "info"
"python/import-alias" = "error"

[references]
citation-paths = ["src", "scripts/paper.py"]
name-paths = ["src", "tests"]
surname-reference-paths = ["src"]
title-acronym-paths = ["src"]
banned-words = ["webel", "mstl"]
surname-directory = "papers"
allowed-names = ["distortion"]
"#;

        let cfg = Config::parse_xpx_toml(
            raw,
            Path::new("/proj"),
            Some(PathBuf::from("/proj/xpx.toml")),
        )
        .expect("valid xpx.toml parses");

        assert_eq!(
            cfg.select(),
            Some(&["pandas".to_string(), "numpy".to_string()][..])
        );
        assert_eq!(
            cfg.ignore(),
            Some(&["pandas/plot-kind-argument".to_string()][..])
        );
        assert_eq!(cfg.fail_on(), Some(FailOn::Warning));
        assert_eq!(cfg.min_severity(), Some(Severity::Info));
        assert_eq!(cfg.unsafe_fixes(), Some(true));
        assert_eq!(cfg.format(), Some(OutputFormat::Concise));
        assert_eq!(cfg.exclude(), Some(&["vendor".to_string()][..]));
        assert_eq!(cfg.extend_exclude(), &["scratch/**".to_string()]);
        assert_eq!(cfg.python_version(), Some(PythonVersion::PY312));
        assert_eq!(cfg.python(), Some(Path::new(".venv/bin/python")));
        assert_eq!(
            cfg.references().citation_paths,
            vec![PathBuf::from("src"), PathBuf::from("scripts/paper.py")]
        );
        assert_eq!(
            cfg.references().name_paths,
            vec![PathBuf::from("src"), PathBuf::from("tests")]
        );
        assert_eq!(
            cfg.references().surname_directory,
            Some(PathBuf::from("papers"))
        );
        assert_eq!(cfg.references().banned_words, vec!["webel", "mstl"]);
        assert_eq!(cfg.references().allowed_names, vec!["distortion"]);
    }

    #[test]
    fn rejects_unknown_keys_and_legacy_xpd_keys() {
        let err = Config::parse_xpx_toml(
            "bogus = 1\n",
            Path::new("/proj"),
            Some(PathBuf::from("/proj/xpx.toml")),
        )
        .expect_err("unknown top-level key must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains("/proj/xpx.toml"), "{msg}");
        assert!(msg.contains("bogus"), "{msg}");

        let ref_err = Config::parse_xpx_toml(
            "[references]\nunknown-ref = []\n",
            Path::new("/proj"),
            Some(PathBuf::from("/proj/xpx.toml")),
        )
        .expect_err("unknown references key must fail");
        assert!(format!("{ref_err:#}").contains("unknown-ref"));

        // `pyproject.toml` with only `[tool.xpd]` is ignored (no legacy shim).
        let xpd_only = "[tool.xpd]\nselect = [\"pandas\"]\n";
        let loaded = Config::parse_pyproject_toml(
            xpd_only,
            Path::new("/proj"),
            Some(PathBuf::from("/proj/pyproject.toml")),
        )
        .expect("pyproject without [tool.xpx] parses as None");
        assert!(loaded.is_none());
    }

    #[test]
    fn validates_selectors_severities_and_python_version() {
        assert!(
            Config::parse_xpx_toml(
                "select = [\"not-a-rule\"]\n",
                Path::new("/proj"),
                Some(PathBuf::from("/proj/xpx.toml")),
            )
            .is_err()
        );
        assert!(
            Config::parse_xpx_toml(
                "[per-file-ignores]\n\"tests/**\" = [\"not-a-rule\"]\n",
                Path::new("/proj"),
                Some(PathBuf::from("/proj/xpx.toml")),
            )
            .is_err()
        );
        assert!(
            Config::parse_xpx_toml(
                "[rules]\n\"not-a-rule\" = \"error\"\n",
                Path::new("/proj"),
                Some(PathBuf::from("/proj/xpx.toml")),
            )
            .is_err()
        );
        assert!(
            Config::parse_xpx_toml(
                "min-severity = \"error\"\nfail-on = \"warning\"\n",
                Path::new("/proj"),
                Some(PathBuf::from("/proj/xpx.toml")),
            )
            .is_err()
        );
        for bad_ver in ["3", "3.12.1", "2.7", "3.6", "3.+12", "py312", ""] {
            assert!(
                Config::parse_xpx_toml(
                    &format!("python-version = \"{bad_ver}\"\n"),
                    Path::new("/proj"),
                    None,
                )
                .is_err(),
                "python-version `{bad_ver}` should be rejected"
            );
        }
    }

    #[test]
    fn per_file_ignores_matches_relative_paths_and_basenames() {
        let cfg = Config::parse_xpx_toml(
            r#"
[per-file-ignores]
"tests/*.py" = ["python/import-alias"]
"tests/**/*.py" = ["python/hasattr-probe"]
"__init__.py" = ["arch/reindex-is-default"]
"#,
            Path::new("/proj"),
            None,
        )
        .expect("valid config");

        let base = RuleSet::default();
        let import_alias = &crate::rules::python::import_alias::RULE;
        let hasattr_probe = &crate::rules::python::hasattr_probe::RULE;
        let reindex = &crate::rules::arch::reindex_is_default::RULE;

        let shallow_test = cfg.rule_set_for_path(&base, Path::new("/proj/tests/a.py"));
        assert!(!shallow_test.is_enabled(import_alias));
        assert!(!shallow_test.is_enabled(hasattr_probe));
        assert!(shallow_test.is_enabled(reindex));

        // `tests/*.py` must not match nested subdirectories (`literal_separator(true)`).
        let nested_test = cfg.rule_set_for_path(&base, Path::new("/proj/tests/sub/b.py"));
        assert!(nested_test.is_enabled(import_alias));
        assert!(!nested_test.is_enabled(hasattr_probe));

        // Basename pattern matches at any nesting depth.
        let init_file = cfg.rule_set_for_path(&base, Path::new("/proj/src/pkg/__init__.py"));
        assert!(!init_file.is_enabled(reindex));
        assert!(init_file.is_enabled(import_alias));

        // Unmatched file borrows base RuleSet without allocation.
        let normal = cfg.rule_set_for_path(&base, Path::new("/proj/src/app.py"));
        assert!(matches!(normal, Cow::Borrowed(_)));
    }

    #[test]
    fn citation_paths_matching_handles_prefixes_directories_and_default_off() {
        let default_cfg = Config::default();
        assert!(!default_cfg.matches_citation_path(Path::new("src/model.py")));

        let cfg = Config::with_citation_paths("/proj", ["src", "scripts/paper.py"]);
        assert!(cfg.matches_citation_path(Path::new("/proj/src/model.py")));
        assert!(cfg.matches_citation_path(Path::new("/proj/src/sub/deep.py")));
        assert!(cfg.matches_citation_path(Path::new("/proj/scripts/paper.py")));
        assert!(!cfg.matches_citation_path(Path::new("/proj/src2/model.py")));
        assert!(!cfg.matches_citation_path(Path::new("/proj/tests/test_model.py")));
        assert!(!cfg.matches_citation_path(Path::new("/other/src/model.py")));

        // Dot means the whole project, never files outside project_root.
        let dot_cfg = Config::with_citation_paths("/proj", ["."]);
        assert!(dot_cfg.matches_citation_path(Path::new("/proj/a.py")));
        assert!(!dot_cfg.matches_citation_path(Path::new("/other/a.py")));
    }

    #[test]
    fn rule_severity_override_precedence_is_deterministic() {
        let cfg = Config::parse_xpx_toml(
            r#"
[rules]
"python" = "hint"
"import-alias" = "warning"
"python/import-alias" = "error"
"#,
            Path::new("/proj"),
            None,
        )
        .expect("valid config");

        let import_alias = &crate::rules::python::import_alias::RULE;
        let hasattr_probe = &crate::rules::python::hasattr_probe::RULE;
        assert_eq!(
            cfg.effective_severity(import_alias, import_alias.severity),
            Severity::Error
        );
        assert_eq!(
            cfg.effective_severity(hasattr_probe, hasattr_probe.severity),
            Severity::Hint
        );
    }

    #[test]
    fn excludes_handle_glob_patterns_and_do_not_match_ancestors_outside_project_root() {
        // Default config (`project_root == ""`) must not exclude files under an explicitly walked
        // directory named `build` (relative or absolute).
        let default_cfg = Config::default();
        let abs_walk_root = Path::new("/tmp/build/myproj");
        assert!(!default_cfg.is_excluded(Path::new("/tmp/build/myproj/src/app.py"), abs_walk_root));
        assert!(
            default_cfg.is_excluded(Path::new("/tmp/build/myproj/build/out.py"), abs_walk_root)
        );
        assert!(!default_cfg.is_excluded(Path::new("build/m.py"), Path::new("build")));
        assert!(default_cfg.is_excluded(Path::new("build/dist/m.py"), Path::new("build")));

        // Even with a project config, walking explicitly inside an excluded dir (`build`) still
        // checks its direct children while excluding nested excluded subdirectories.
        let cfg = Config::parse_xpx_toml(
            r#"
extend-exclude = ["generated/**", "tests/*.py", "./root_only.py"]
"#,
            Path::new("/tmp/build/myproj"),
            None,
        )
        .expect("valid config");
        assert!(!cfg.is_excluded(Path::new("/tmp/build/myproj/src/app.py"), abs_walk_root));
        assert!(cfg.is_excluded(
            Path::new("/tmp/build/myproj/generated/sub/mod.py"),
            abs_walk_root
        ));
        assert!(cfg.is_excluded(Path::new("/tmp/build/myproj/tests/a.py"), abs_walk_root));
        assert!(!cfg.is_excluded(Path::new("/tmp/build/myproj/tests/sub/b.py"), abs_walk_root));
        assert!(cfg.is_excluded(Path::new("/tmp/build/myproj/root_only.py"), abs_walk_root));
        assert!(!cfg.is_excluded(
            Path::new("/tmp/build/myproj/sub/root_only.py"),
            abs_walk_root
        ));
        // Explicitly walking `/tmp/build/myproj/build` or `/tmp/build/myproj/generated` still
        // checks their direct children while excluding nested excluded subdirectories.
        let build_walk = Path::new("/tmp/build/myproj/build");
        assert!(!cfg.is_excluded(Path::new("/tmp/build/myproj/build/m.py"), build_walk));
        assert!(cfg.is_excluded(Path::new("/tmp/build/myproj/build/dist/m.py"), build_walk));
        let gen_walk = Path::new("/tmp/build/myproj/generated");
        assert!(!cfg.is_excluded(
            Path::new("/tmp/build/myproj/generated/sub/mod.py"),
            gen_walk
        ));

        // Anchored excludes from a config outside the walked tree do not reanchor to `walk_root`.
        let external_walk = Path::new("/other/pkg");
        assert!(!cfg.is_excluded(Path::new("/other/pkg/root_only.py"), external_walk));
        assert!(cfg.is_excluded(Path::new("/other/pkg/build/out.py"), external_walk));

        // Directory-only wildcard excludes (`/**`, trailing `/`) must not skip regular files.
        let star_dirs = Config::parse_xpx_toml("exclude = [\"*/**\"]\n", Path::new("/proj"), None)
            .expect("valid config");
        let root = Path::new("/proj");
        assert!(!star_dirs.is_excluded_entry(Path::new("/proj/main.py"), root, false));
        assert!(star_dirs.is_excluded_entry(Path::new("/proj/src/app.py"), root, false));

        let dir_only_cfg = Config::parse_xpx_toml(
            "exclude = [\"gen*/**\", \"src/*/**\", \"nested/**/**\"]\n",
            Path::new("/proj"),
            None,
        )
        .expect("valid config");
        assert!(!dir_only_cfg.is_excluded_entry(Path::new("/proj/main.py"), root, false));
        assert!(!dir_only_cfg.is_excluded_entry(Path::new("/proj/generate.py"), root, false));
        assert!(!dir_only_cfg.is_excluded_entry(Path::new("/proj/src/app.py"), root, false));
        assert!(dir_only_cfg.is_excluded_entry(Path::new("/proj/generated"), root, true));
        assert!(dir_only_cfg.is_excluded_entry(Path::new("/proj/generated/x.py"), root, false));
        assert!(dir_only_cfg.is_excluded_entry(Path::new("/proj/src/sub/deep.py"), root, false));
        assert!(!dir_only_cfg.is_excluded_entry(
            Path::new("/proj/nested/a.py"),
            Path::new("/proj/nested"),
            false
        ));
    }

    #[test]
    fn glob_validation_rejects_pathological_absolute_and_negation_patterns_and_anchors_dot_slash() {
        // Pathological brace expansion must return an error instead of panicking.
        let pathological = format!("{}x{}", "{a,b".repeat(90), "}".repeat(90));
        assert!(
            Config::parse_xpx_toml(
                &format!("exclude = [\"{pathological}\"]\n"),
                Path::new("/proj"),
                None,
            )
            .is_err()
        );

        // Leading `/`, `!`, `.//`, and Windows drive prefixes are rejected strictly.
        for bad in ["/gen", "!gen/**", ".//foo.py", "C:/gen", "C:\\gen"] {
            assert!(
                Config::parse_xpx_toml(
                    &format!("exclude = ['{bad}']\n"),
                    Path::new("/proj"),
                    None,
                )
                .is_err(),
                "exclude `{bad}` should be rejected"
            );
        }

        // Strict TOML types: reject positional arrays for tables and table-encoded unit enums.
        for bad_toml in [
            "references = [[\"src\"]]\n",
            "library-versions = [\"pandas>=3.0\"]\n",
            "[library-versions]\npandas = 3.0\n",
            "fail-on = { never = {} }\n",
            "min-severity = { error = {} }\n",
            "format = { json = {} }\n",
            "[rules]\n\"python\" = { info = {} }\n",
        ] {
            assert!(
                Config::parse_xpx_toml(bad_toml, Path::new("/proj"), None).is_err(),
                "non-canonical TOML `{bad_toml}` should be rejected"
            );
        }
        assert!(
            Config::parse_pyproject_toml("[tool]\nxpx = []\n", Path::new("/proj"), None).is_err()
        );
        assert!(Config::parse_pyproject_toml("tool = []\n", Path::new("/proj"), None).is_err());
        assert!(
            Config::parse_pyproject_toml(
                "tool = [{ ignore = [\"python\"] }]\n",
                Path::new("/proj"),
                None,
            )
            .is_err()
        );

        // `./style.py` stays root-anchored and must not match nested `sub/style.py`.
        let anchored = Config::parse_xpx_toml(
            "[per-file-ignores]\n\"./style.py\" = [\"python/import-alias\"]\n",
            Path::new("/proj"),
            None,
        )
        .expect("valid config");
        let base = RuleSet::default();
        let rule = &crate::rules::python::import_alias::RULE;
        assert!(
            !anchored
                .rule_set_for_path(&base, Path::new("/proj/style.py"))
                .is_enabled(rule)
        );
        assert!(
            anchored
                .rule_set_for_path(&base, Path::new("/proj/sub/style.py"))
                .is_enabled(rule)
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_parent_dir_resolves_through_filesystem_for_citations_and_discovery() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("xpx-symlink-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let real_pkg = tmp.join("real/pkg");
        let real_src = tmp.join("real/src");
        let fake_proj = tmp.join("fake");
        let fake_src = fake_proj.join("src");
        let shared = tmp.join("shared");
        fs::create_dir_all(&real_pkg).expect("create real/pkg");
        fs::create_dir_all(&real_src).expect("create real/src");
        fs::create_dir_all(&fake_src).expect("create fake/src");
        fs::create_dir_all(&shared).expect("create shared");
        symlink(&real_pkg, fake_proj.join("link")).expect("create symlink");

        let real_file = real_src.join("a.py");
        let fake_file = fake_src.join("a.py");
        fs::write(&real_file, "x = 1\n").expect("write real a.py");
        fs::write(&fake_file, "x = 1\n").expect("write fake a.py");

        // `fake/link/../src` resolves on disk to `real/src`, NOT `fake/src`.
        let cfg = Config::with_citation_paths(&fake_proj, ["link/../src"]);
        assert!(cfg.matches_citation_path(&real_file));
        assert!(!cfg.matches_citation_path(&fake_file));

        // Config discovery through `fake/link/../src/a.py` finds `real/xpx.toml`.
        fs::write(tmp.join("real/xpx.toml"), "format = \"json\"\n").expect("write real xpx.toml");
        let discovered =
            Config::discover(&[fake_proj.join("link/../src/a.py")]).expect("discover via symlink");
        assert_eq!(discovered.format(), Some(OutputFormat::Json));

        // Trailing symlinks after `..` must NOT be dereferenced (e.g. symlinked `xpx.toml`
        // loaded via `sub/../xpx.toml` stays anchored at `fake_proj`, not `shared`).
        let shared_cfg = shared.join("xpx.toml");
        fs::write(&shared_cfg, "[references]\ncitation-paths = [\"src\"]\n")
            .expect("write shared xpx.toml");
        symlink(&shared_cfg, fake_proj.join("xpx.toml")).expect("symlink xpx.toml");
        let loaded = Config::load_file(&fake_src.join("../xpx.toml")).expect("load symlink cfg");
        assert!(loaded.matches_citation_path(&fake_file));

        // Symlinked project root + `..` + symlinked leaf file keeps `per-file-ignores` and
        // `citation-paths` matching via the canonical project root before dereferencing the leaf.
        let alias = tmp.join("alias");
        symlink(&fake_proj, &alias).expect("symlink project alias");
        let ext_file = shared.join("ext.py");
        fs::write(&ext_file, "x = 1\n").expect("write ext.py");
        let leaf_link = fake_src.join("link.py");
        symlink(&ext_file, &leaf_link).expect("symlink leaf file");
        let alias_cfg = Config::parse_xpx_toml(
            "[per-file-ignores]\n\"src/**\" = [\"python/import-alias\"]\n[references]\ncitation-paths = [\"src\"]\n",
            &alias,
            None,
        )
        .expect("valid alias config");
        let via_parent = alias.join("src/../src/link.py");
        assert!(alias_cfg.matches_citation_path(&via_parent));
        assert!(
            !alias_cfg
                .rule_set_for_path(&RuleSet::default(), &via_parent)
                .is_enabled(&crate::rules::python::import_alias::RULE)
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
