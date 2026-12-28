use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::marker::PhantomData;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use ignore::types::TypesBuilder;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, PythonVersion, Stmt};
use ruff_python_parser::parse_module;
use rustc_hash::FxHashSet;
use serde::Deserialize;
use serde::de::{self, MapAccess, Visitor, value::MapAccessDeserializer};
use unicode_normalization::UnicodeNormalization;

use crate::diagnostic::OutputFormat;
use crate::registry::{RuleMeta, RuleSet, Severity, is_known_selector};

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
struct Named<T: ValueEnum>(T);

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
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct RawConfig {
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
}

#[derive(Debug, Deserialize)]
struct PyProject {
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

#[derive(Debug, Default)]
pub struct CollectedReferences {
    source_words: FxHashSet<String>,
    long_source_words: FxHashSet<String>,
    max_long_word_len: usize,
    allowed_names: FxHashSet<String>,
}

impl CollectedReferences {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.source_words.is_empty()
    }

    #[must_use]
    pub fn source_words(&self) -> &FxHashSet<String> {
        &self.source_words
    }

    #[must_use]
    pub fn matches_name(&self, raw: &str) -> bool {
        if self.source_words.is_empty() || raw.is_empty() {
            return false;
        }
        let lower_exact = raw.to_lowercase();
        if self.allowed_names.contains(&lower_exact) {
            return false;
        }

        let words = split_identifier_words(raw);
        if words.is_empty() {
            return false;
        }
        if words.iter().any(|word| {
            self.source_words.contains(word) || letter_segments_match(word, &self.source_words)
        }) {
            return true;
        }
        if words.len() < 2 || self.long_source_words.is_empty() {
            return false;
        }

        let mut joined = String::new();
        for start in 0..words.len() {
            joined.clear();
            joined.push_str(&words[start]);
            for word in &words[start + 1..] {
                joined.push_str(word);
                if joined.len() > self.max_long_word_len {
                    break;
                }
                if joined.len() >= 6 && self.long_source_words.contains(&joined) {
                    return true;
                }
            }
        }
        false
    }
}

#[derive(Debug)]
struct CompiledMatchers {
    per_file_ignores: Vec<CompiledPerFileIgnore>,
    excludes: Vec<CompiledExcludeEntry>,
    citation_paths: Vec<ResolvedReferencePath>,
    name_paths: Vec<ResolvedReferencePath>,
    canonical_project_root: Option<PathBuf>,
    collected_references: OnceLock<CollectedReferences>,
}

/// Validated project configuration loaded from `xpx.toml`, `pyproject.toml`, or defaults.
#[derive(Debug, Clone)]
pub struct Config {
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
            compiled: Arc::new(CompiledMatchers {
                per_file_ignores: Vec::new(),
                excludes,
                citation_paths: Vec::new(),
                name_paths: Vec::new(),
                canonical_project_root,
                collected_references: OnceLock::new(),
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
        config.references = references;
        config.compiled = Arc::new(CompiledMatchers {
            per_file_ignores: Vec::new(),
            excludes: config.compiled.excludes.clone(),
            citation_paths,
            name_paths,
            canonical_project_root: config.compiled.canonical_project_root.clone(),
            collected_references: OnceLock::new(),
        });
        config
    }

    /// Discover configuration by walking up from `paths` (or CWD when checking default `.`/stdin).
    ///
    /// In each directory, `xpx.toml` takes precedence over `pyproject.toml`. A `pyproject.toml`
    /// without `[tool.xpx]` is skipped so discovery continues to parent directories.
    pub fn discover(paths: &[PathBuf]) -> Result<Self> {
        let cwd =
            std::env::current_dir().context("failed to determine current working directory")?;
        let start_dir = discovery_start_dir(paths, &cwd);

        for dir in start_dir.ancestors() {
            let xpx_toml = dir.join("xpx.toml");
            if probe_config_file(&xpx_toml)? {
                return Self::load_xpx_file(&xpx_toml, dir);
            }

            let pyproject = dir.join("pyproject.toml");
            if probe_config_file(&pyproject)? {
                let raw = fs::read_to_string(&pyproject).with_context(|| {
                    format!(
                        "failed to read configuration file `{}`",
                        pyproject.display()
                    )
                })?;
                if let Some(config) = Self::parse_pyproject_toml(&raw, dir, Some(pyproject))? {
                    return Ok(config);
                }
            }
        }

        Ok(Self::default())
    }

    /// Load configuration explicitly from `path` (`xpx.toml` or `pyproject.toml`).
    pub fn load_file(path: &Path) -> Result<Self> {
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

        if path
            .file_name()
            .is_some_and(|name| name == "pyproject.toml")
        {
            let content = fs::read_to_string(path).with_context(|| {
                format!("failed to read configuration file `{}`", path.display())
            })?;
            Self::parse_pyproject_toml(&content, &project_root, Some(path.to_path_buf()))?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "configuration file `{}` does not contain a `[tool.xpx]` table",
                        path.display()
                    )
                })
        } else {
            Self::load_xpx_file(path, &project_root)
        }
    }

    fn load_xpx_file(path: &Path, project_root: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read configuration file `{}`", path.display()))?;
        Self::parse_xpx_toml(&content, project_root, Some(path.to_path_buf()))
    }

    /// Parse top-level `xpx.toml` contents strictly.
    pub fn parse_xpx_toml(
        content: &str,
        project_root: &Path,
        source_file: Option<PathBuf>,
    ) -> Result<Self> {
        let raw: RawConfig = toml::from_str(content)
            .map_err(|err| format_parse_error(source_file.as_deref(), &err))?;
        Self::from_raw(raw, project_root, source_file)
    }

    /// Parse `pyproject.toml` contents, returning `Ok(None)` when no `[tool.xpx]` table is present.
    pub fn parse_pyproject_toml(
        content: &str,
        project_root: &Path,
        source_file: Option<PathBuf>,
    ) -> Result<Option<Self>> {
        let pyproject: PyProject = toml::from_str(content)
            .map_err(|err| format_parse_error(source_file.as_deref(), &err))?;
        let Some(raw) = pyproject.tool.and_then(|tool| tool.xpx) else {
            return Ok(None);
        };
        Self::from_raw(raw, project_root, source_file).map(Some)
    }

    fn from_raw(raw: RawConfig, project_root: &Path, source_file: Option<PathBuf>) -> Result<Self> {
        let label = config_label(source_file.as_deref());
        validate_raw_config(&raw, &label)?;

        let python_version = raw
            .python_version
            .as_deref()
            .map(|v| parse_python_version(v, &label))
            .transpose()?;

        let python = raw
            .python
            .map(|p| validate_nonempty_path(&p, "python", &label))
            .transpose()?;

        let references = validate_references(raw.references, &label)?;
        let project_root = resolve_existing_or_lexical(project_root);
        let canonical_project_root = canonicalize_if_nonempty(&project_root);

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

        let rules: BTreeMap<String, Severity> =
            raw.rules.into_iter().map(|(k, v)| (k, v.0)).collect();

        Ok(Self {
            project_root,
            source_file,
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
            compiled: Arc::new(CompiledMatchers {
                per_file_ignores,
                excludes,
                citation_paths,
                name_paths,
                canonical_project_root,
                collected_references: OnceLock::new(),
            }),
        })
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

    #[must_use]
    pub fn python(&self) -> Option<&Path> {
        self.python.as_deref()
    }

    #[must_use]
    pub fn references(&self) -> &ReferencesConfig {
        &self.references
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
    /// Borrows `base` without allocation when no `per-file-ignores` pattern matches `path`.
    #[must_use]
    pub fn rule_set_for_path<'a>(&self, base: &'a RuleSet, path: &Path) -> Cow<'a, RuleSet> {
        if self.compiled.per_file_ignores.is_empty() {
            return Cow::Borrowed(base);
        }

        let rel = project_relative_path(
            &self.project_root,
            self.compiled.canonical_project_root.as_deref(),
            path,
        );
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
            Cow::Borrowed(base)
        } else {
            Cow::Owned(base.without_selectors(&ignored))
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
    /// When `name-paths` is empty, checks the entire project (returns `true`).
    #[must_use]
    pub fn matches_name_path(&self, path: &Path) -> bool {
        if self.compiled.name_paths.is_empty() {
            return true;
        }
        self.matches_reference_paths(&self.compiled.name_paths, path)
    }

    /// Lazily collect and cache project-wide source words configured under `[references]`.
    #[must_use]
    pub fn collected_references(&self) -> &CollectedReferences {
        self.compiled
            .collected_references
            .get_or_init(|| collect_references(&self.project_root, &self.references, self))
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

fn config_label(source_file: Option<&Path>) -> String {
    source_file.map_or_else(
        || "configuration".to_string(),
        |path| format!("configuration file `{}`", path.display()),
    )
}

fn format_parse_error(source_file: Option<&Path>, err: &toml::de::Error) -> anyhow::Error {
    anyhow::anyhow!("failed to parse {}: {err}", config_label(source_file))
}

fn validate_raw_config(raw: &RawConfig, label: &str) -> Result<()> {
    if let Some(select) = &raw.select {
        validate_selectors(select, "select", label)?;
    }
    if let Some(ignore) = &raw.ignore {
        validate_selectors(ignore, "ignore", label)?;
    }
    for (pattern, selectors) in &raw.per_file_ignores {
        for selector in selectors {
            if !is_known_selector(selector) {
                bail!(
                    "invalid {label}: unknown rule or pack selector `{selector}` in `per-file-ignores.\"{pattern}\"`"
                );
            }
        }
    }
    for selector in raw.rules.keys() {
        if !is_known_selector(selector) {
            bail!("invalid {label}: unknown rule or pack selector `{selector}` in `rules`");
        }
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

fn validate_selectors(selectors: &[String], field: &str, label: &str) -> Result<()> {
    for selector in selectors {
        if !is_known_selector(selector) {
            bail!("invalid {label}: unknown rule or pack selector `{selector}` in `{field}`");
        }
    }
    Ok(())
}

fn parse_python_version(raw: &str, label: &str) -> Result<PythonVersion> {
    let trimmed = raw.trim();
    let Some((major_s, minor_s)) = trimmed.split_once('.') else {
        bail!(
            "invalid {label}: invalid `python-version` `{raw}`: expected `major.minor` (e.g. `3.12`)"
        );
    };
    if major_s.is_empty()
        || minor_s.is_empty()
        || !major_s.bytes().all(|b| b.is_ascii_digit())
        || !minor_s.bytes().all(|b| b.is_ascii_digit())
    {
        bail!(
            "invalid {label}: invalid `python-version` `{raw}`: expected `major.minor` (e.g. `3.12`)"
        );
    }
    let version: PythonVersion = trimmed.parse().map_err(|err| {
        anyhow::anyhow!("invalid {label}: invalid `python-version` `{raw}`: {err}")
    })?;
    if version < PythonVersion::lowest() || version > PythonVersion::latest() {
        bail!(
            "invalid {label}: unsupported `python-version` `{version}`: expected {} through {}",
            PythonVersion::lowest(),
            PythonVersion::latest()
        );
    }
    Ok(version)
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
        banned_words: validate_words(raw.banned_words, "references.banned-words")?,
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

fn normalize_glob_pattern(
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
fn resolve_existing_or_lexical(path: &Path) -> PathBuf {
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

#[derive(Debug, Default, Clone, Copy)]
struct ReferenceExtractFlags {
    acronyms: bool,
    surnames: bool,
}

fn collect_references(
    project_root: &Path,
    references: &ReferencesConfig,
    config: &Config,
) -> CollectedReferences {
    if references.banned_words.is_empty()
        && references.surname_directory.is_none()
        && references.title_acronym_paths.is_empty()
        && references.surname_reference_paths.is_empty()
    {
        return CollectedReferences::default();
    }

    let allowed_names: FxHashSet<String> = references
        .allowed_names
        .iter()
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    let allowed_folded: FxHashSet<String> = references
        .allowed_names
        .iter()
        .map(|name| fold_ascii_alnum(name))
        .filter(|name| !name.is_empty())
        .collect();

    let mut source_words: FxHashSet<String> = FxHashSet::default();
    let mut insert_word = |word: String| {
        if !word.is_empty() && !allowed_names.contains(&word) && !allowed_folded.contains(&word) {
            source_words.insert(word);
        }
    };

    for raw in &references.banned_words {
        insert_word(fold_ascii_alnum(raw));
    }

    if let Some(dir) = &references.surname_directory {
        let resolved_dir = resolve_reference_entry_path(project_root, dir);
        collect_surnames_from_directory(&resolved_dir, &mut insert_word);
    }

    if !references.title_acronym_paths.is_empty() || !references.surname_reference_paths.is_empty()
    {
        let mut files: BTreeMap<PathBuf, ReferenceExtractFlags> = BTreeMap::new();
        for path in &references.title_acronym_paths {
            let resolved = resolve_reference_entry_path(project_root, path);
            for file in collect_reference_python_files(&resolved, config) {
                files.entry(file).or_default().acronyms = true;
            }
        }
        for path in &references.surname_reference_paths {
            let resolved = resolve_reference_entry_path(project_root, path);
            for file in collect_reference_python_files(&resolved, config) {
                files.entry(file).or_default().surnames = true;
            }
        }
        for (file, flags) in files {
            collect_from_python_references(&file, flags, &mut insert_word);
        }
    }

    let mut long_source_words: FxHashSet<String> = FxHashSet::default();
    let mut max_long_word_len = 0usize;
    for word in &source_words {
        if word.len() >= 6 {
            max_long_word_len = max_long_word_len.max(word.len());
            long_source_words.insert(word.clone());
        }
    }

    CollectedReferences {
        source_words,
        long_source_words,
        max_long_word_len,
        allowed_names,
    }
}

fn resolve_reference_entry_path(project_root: &Path, entry: &Path) -> PathBuf {
    let joined = if entry.is_absolute() || project_root.as_os_str().is_empty() {
        entry.to_path_buf()
    } else {
        project_root.join(entry)
    };
    resolve_existing_or_lexical(&joined)
}

fn collect_reference_python_files(root: &Path, config: &Config) -> Vec<PathBuf> {
    if !root.exists() {
        return Vec::new();
    }
    if root.is_file() {
        return vec![fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())];
    }

    let mut types = TypesBuilder::new();
    types.add_defaults();
    types.select("py");
    let Ok(matcher) = types.build() else {
        return Vec::new();
    };

    let walk_config = config.clone();
    let walk_root = root.to_path_buf();
    let mut builder = WalkBuilder::new(root);
    builder.types(matcher);
    builder.filter_entry(move |entry| {
        entry.depth() == 0
            || !walk_config.is_excluded_entry(
                entry.path(),
                &walk_root,
                entry.file_type().is_some_and(|ft| ft.is_dir()),
            )
    });

    let mut out = Vec::new();
    for entry in builder.build().flatten() {
        if entry.file_type().is_some_and(|ft| ft.is_file()) {
            let path = entry.into_path();
            out.push(fs::canonicalize(&path).unwrap_or(path));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn collect_surnames_from_directory(dir: &Path, insert: &mut impl FnMut(String)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir()) || entry.path().is_dir();
        if is_dir && let Some(name) = entry.file_name().to_str() {
            names.push(name.to_owned());
        }
    }
    names.sort();
    for name in names {
        if let Some(surname) = extract_surname_from_dir_name(&name) {
            insert(surname);
        }
    }
}

fn extract_surname_from_dir_name(name: &str) -> Option<String> {
    let mut letter_end = 0usize;
    let mut letter_count = 0usize;
    for (idx, ch) in name.char_indices() {
        if ch.is_alphabetic() && ch.is_lowercase() {
            letter_count += 1;
            letter_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if letter_count < 4 {
        return None;
    }
    let bytes = &name.as_bytes()[letter_end..];
    if bytes.len() < 4 || !bytes[..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    if bytes.get(4).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let folded = fold_ascii_letters(&name[..letter_end]);
    (folded.len() >= 4).then_some(folded)
}

struct DocstringCollector<'a> {
    docstrings: Vec<&'a str>,
}

impl<'a> DocstringCollector<'a> {
    fn record_body(&mut self, body: &'a [Stmt]) {
        if let Some(Stmt::Expr(expr_stmt)) = body.first()
            && let Expr::StringLiteral(doc) = expr_stmt.value.as_ref()
        {
            self.docstrings.push(doc.value.to_str());
        }
    }
}

impl<'a> StatementVisitor<'a> for DocstringCollector<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(func) => self.record_body(&func.body),
            Stmt::ClassDef(cls) => self.record_body(&cls.body),
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

fn collect_from_python_references(
    path: &Path,
    flags: ReferenceExtractFlags,
    insert: &mut impl FnMut(String),
) {
    let Ok(source) = fs::read_to_string(path) else {
        return;
    };
    if !source.contains("References") {
        return;
    }
    let Ok(parsed) = parse_module(&source) else {
        return;
    };

    let mut collector = DocstringCollector {
        docstrings: Vec::new(),
    };
    collector.record_body(&parsed.syntax().body);
    collector.visit_body(&parsed.syntax().body);

    for doc in collector.docstrings {
        for section in extract_references_sections(doc) {
            if flags.acronyms {
                extract_title_acronyms(&section, insert);
            }
            if flags.surnames {
                extract_reference_surnames(&section, insert);
            }
        }
    }
}

fn is_section_underline(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 3 && (trimmed.bytes().all(|b| b == b'-') || trimmed.bytes().all(|b| b == b'='))
}

fn extract_references_sections(docstring: &str) -> Vec<Vec<&str>> {
    let lines: Vec<&str> = docstring.lines().collect();
    let mut sections = Vec::new();
    let mut i = 0usize;
    while i + 1 < lines.len() {
        if lines[i].trim() == "References" && is_section_underline(lines[i + 1]) {
            i += 2;
            let start = i;
            while i < lines.len() {
                if !lines[i].trim().is_empty()
                    && lines
                        .get(i + 1)
                        .is_some_and(|next| is_section_underline(next))
                {
                    break;
                }
                i += 1;
            }
            sections.push(lines[start..i].to_vec());
        } else {
            i += 1;
        }
    }
    sections
}

fn extract_title_acronyms(lines: &[&str], insert: &mut impl FnMut(String)) {
    let joined = lines.join(" ");
    let mut rest = joined.as_str();
    while let Some((open_idx, close_ch)) = find_next_open_quote(rest) {
        let after_open = &rest[open_idx..];
        let mut chars = after_open.chars();
        chars.next();
        let inside_start = chars.as_str();
        let Some(close_idx) = inside_start.find(close_ch) else {
            break;
        };
        let title = &inside_start[..close_idx];
        if let Some(acronym) = parse_leading_title_acronym(title) {
            insert(acronym);
        }
        rest = &inside_start[close_idx + close_ch.len_utf8()..];
    }
}

fn find_next_open_quote(text: &str) -> Option<(usize, char)> {
    text.char_indices().find_map(|(idx, ch)| match ch {
        '"' => Some((idx, '"')),
        '\u{201C}' => Some((idx, '\u{201D}')),
        _ => None,
    })
}

fn parse_leading_title_acronym(title: &str) -> Option<String> {
    let trimmed = title.trim_start();
    let (prefix, _) = trimmed.split_once(':')?;
    let token = prefix.trim_end();
    if token.is_empty()
        || !token
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic())
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let has_consecutive_upper = token
        .as_bytes()
        .windows(2)
        .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase());
    if !has_consecutive_upper {
        return None;
    }
    // Reject titlecase prefixes before hyphens such as `"Part-II:"`.
    if token.contains('-')
        && token.split('-').any(|seg| {
            let b = seg.as_bytes();
            b.len() >= 2 && b[0].is_ascii_uppercase() && b[1..].iter().all(u8::is_ascii_lowercase)
        })
    {
        return None;
    }
    let folded = fold_ascii_alnum(token);
    (folded.len() >= 2).then_some(folded)
}

fn extract_reference_surnames(lines: &[&str], insert: &mut impl FnMut(String)) {
    let Some(base_indent) = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_indent(line))
        .min()
    else {
        return;
    };

    for &line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = leading_indent(line);
        let has_marker = starts_with_ref_marker(trimmed);
        if indent > base_indent && !has_marker {
            continue;
        }
        if let Some(surname) = parse_first_author_surname(trimmed) {
            insert(surname);
        }
    }
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

fn starts_with_ref_marker(trimmed: &str) -> bool {
    trimmed.starts_with(".. [")
        || trimmed.starts_with('[')
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
}

fn strip_ref_prefix(mut s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("..") {
        s = rest.trim_start();
    }
    if s.starts_with('[')
        && let Some(end) = s.find(']')
    {
        s = s[end + 1..].trim_start();
    } else if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
        s = rest.trim_start();
    } else {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Some(rest) = s[digits..].strip_prefix('.')
            && rest.starts_with([' ', '\t'])
        {
            s = rest.trim_start();
        }
    }
    s
}

fn skip_leading_initials(mut s: &str) -> &str {
    loop {
        let mut chars = s.chars();
        let Some(first) = chars.next() else {
            break;
        };
        if !first.is_uppercase() {
            break;
        }
        let Some('.') = chars.next() else {
            break;
        };
        let rest = chars.as_str();
        if rest.starts_with([' ', '\t']) {
            s = rest.trim_start();
        } else {
            break;
        }
    }
    s
}

fn skip_nobiliary_particles(mut s: &str) -> &str {
    while let Some((word, rest)) = s.split_once([' ', '\t']) {
        let lower = word.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "de" | "del" | "della" | "der" | "di" | "du" | "la" | "le" | "van" | "von"
        ) {
            s = rest.trim_start();
        } else {
            break;
        }
    }
    s
}

fn has_author_entry_continuation(after: &str) -> bool {
    if after.starts_with(',') {
        return true;
    }
    if !after.starts_with([' ', '\t']) {
        return false;
    }
    let rest = after.trim_start();
    if rest.starts_with("et al.") || rest.starts_with("and ") || rest.starts_with("& ") {
        return true;
    }
    let digits = rest.strip_prefix('(').unwrap_or(rest);
    digits.len() >= 4
        && digits.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && !digits.as_bytes().get(4).is_some_and(u8::is_ascii_digit)
}

fn parse_first_author_surname(line: &str) -> Option<String> {
    let stripped = strip_ref_prefix(line);
    let after_initials = skip_leading_initials(stripped);
    let rest = skip_nobiliary_particles(after_initials);
    let first_ch = rest.chars().next()?;
    if !first_ch.is_uppercase() {
        return None;
    }
    let end = rest
        .char_indices()
        .find(|&(_, ch)| !ch.is_alphabetic() && !matches!(ch, '-' | '\'' | '\u{2019}'))
        .map_or(rest.len(), |(idx, _)| idx);
    let surname = &rest[..end];
    if matches!(
        surname,
        "In" | "See"
            | "From"
            | "For"
            | "The"
            | "Note"
            | "Notes"
            | "Table"
            | "Figure"
            | "Section"
            | "Chapter"
            | "Appendix"
            | "Equation"
            | "Theorem"
            | "Lemma"
            | "Corollary"
            | "Copyright"
            | "Proceedings"
            | "Journal"
    ) {
        return None;
    }
    if !has_author_entry_continuation(&rest[end..]) {
        return None;
    }
    let folded = fold_ascii_letters(surname);
    (folded.len() >= 4).then_some(folded)
}

fn fold_ascii_letters(input: &str) -> String {
    if input.is_ascii() {
        input
            .bytes()
            .filter(u8::is_ascii_alphabetic)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect()
    } else {
        input
            .nfkd()
            .filter(char::is_ascii_alphabetic)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
}

fn fold_ascii_alnum(input: &str) -> String {
    if input.is_ascii() {
        input
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect()
    } else {
        input
            .nfkd()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
}

fn split_identifier_words(raw: &str) -> Vec<String> {
    let mut words = Vec::new();
    for chunk in raw.split(|c: char| !c.is_alphanumeric()) {
        if chunk.is_empty() {
            continue;
        }
        let chars: Vec<(usize, char)> = chunk.char_indices().collect();
        let mut word_start = 0usize;
        for idx in 1..chars.len() {
            let prev = chars[idx - 1].1;
            let curr = chars[idx].1;
            let next = chars.get(idx + 1).map(|&(_, c)| c);
            let split = (curr.is_uppercase() && (prev.is_lowercase() || prev.is_numeric()))
                || (curr.is_uppercase()
                    && prev.is_uppercase()
                    && next.is_some_and(char::is_lowercase));
            if split {
                let folded = fold_ascii_alnum(&chunk[word_start..chars[idx].0]);
                if !folded.is_empty() {
                    words.push(folded);
                }
                word_start = chars[idx].0;
            }
        }
        let folded = fold_ascii_alnum(&chunk[word_start..]);
        if !folded.is_empty() {
            words.push(folded);
        }
    }
    words
}

fn letter_segments_match(word: &str, source_words: &FxHashSet<String>) -> bool {
    if !word.bytes().any(|b| b.is_ascii_digit()) {
        return false;
    }
    word.split(|c: char| !c.is_ascii_alphabetic())
        .any(|seg| !seg.is_empty() && source_words.contains(seg))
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

    #[test]
    fn reference_extractors_handle_surnames_acronyms_nfkd_and_word_splitting() {
        assert_eq!(
            extract_surname_from_dir_name("webel2025study").as_deref(),
            Some("webel")
        );
        assert_eq!(
            extract_surname_from_dir_name("müller2024paper").as_deref(),
            Some("muller")
        );
        assert_eq!(extract_surname_from_dir_name("kim2025short"), None);
        assert_eq!(extract_surname_from_dir_name("Webel2025Upper"), None);
        assert_eq!(extract_surname_from_dir_name("webel20251"), None);

        let mut acronyms = Vec::new();
        extract_title_acronyms(
            &[
                r#"Smith (2020). "MSTL: A Seasonal-Trend"#,
                r#"  Decomposition Algorithm.""#,
                r#"Chen (2016). "XGBoost: A Scalable System.""#,
                r#"Hyndman (2021). "Forecasting: Principles and Practice.""#,
                r#"Anon (2022). "Part-II: Not an acronym.""#,
            ],
            &mut |w| acronyms.push(w),
        );
        assert_eq!(acronyms, vec!["mstl", "xgboost"]);

        let mut surnames = Vec::new();
        extract_reference_surnames(
            &[
                r#".. [1] Müller, A., & Lee, B. (2019). "MSTL: A model.""#,
                "   Journal of Statistics, 10(2), 1-20.",
                "   Decomposition Algorithm.",
                r#"Smith (2020). "Another.""#,
                r#"R. B. Cleveland, W. S. Cleveland (1990). "STL: ...""#,
                r#"van der Waals, J. D. (1873). "Continuity.""#,
                r#"Lee, K. (2020). "Short surname.""#,
            ],
            &mut |w| surnames.push(w),
        );
        assert_eq!(surnames, vec!["muller", "smith", "cleveland", "waals"]);

        assert_eq!(
            split_identifier_words("getMSTLWindow_v2"),
            vec!["get", "mstl", "window", "v2"]
        );
        assert_eq!(split_identifier_words("MüllerFit"), vec!["muller", "fit"]);
    }
}
