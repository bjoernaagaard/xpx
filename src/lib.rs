mod architecture;
pub mod baseline;
pub mod checker;
pub mod config;
pub mod diagnostic;
pub mod edits;
pub mod notebook;
mod policy;
mod references;
pub mod registry;
pub mod rules;
mod semantic_driver;
pub mod suppression;
#[cfg(feature = "typed")]
pub mod types;
pub mod upgrade;
pub mod versions;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::hash_map::Entry;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use ignore::WalkBuilder;
use ignore::types::TypesBuilder;
use rayon::prelude::*;
use ruff_python_parser::parse_module;
use ruff_source_file::{LineColumn, LineIndex};
use rustc_hash::{FxHashMap, FxHashSet};

pub use ruff_diagnostics as diagnostics;
pub use ruff_python_ast as python_ast;
pub use ruff_python_codegen as python_codegen;
pub use ruff_python_edits as python_edits;
pub use ruff_python_importer as python_importer;
pub use ruff_python_index as python_index;
pub use ruff_python_parser as python_parser;
pub use ruff_python_semantic as python_semantic;
pub use ruff_python_trivia as python_trivia;
pub use ruff_source_file as source_file;
pub use ruff_text_size as text_size;

use crate::checker::{Checker, ModuleInput};
use crate::config::{Config, TypeCheckMode};
use crate::diagnostic::{
    AppliedFixRecord, Diagnostic, apply_fixes_refs_with_edits, apply_fixes_with_edits,
    collect_import_from_ranges_from_body,
};
use crate::notebook::{NotebookMap, NotebookMaps};
use crate::registry::{RuleSet, Severity};
use ruff_diagnostics::Edit;
use ruff_python_ast::PythonVersion;
use ruff_text_size::{Ranged, TextRange, TextSize};

const MAX_FIX_ITERATIONS: usize = 10;

#[cfg(test)]
thread_local! {
    static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_parse() {
    PARSES.set(PARSES.get() + 1);
}

#[derive(Debug, Clone)]
pub struct SyntaxDiagnostic {
    pub path: PathBuf,
    /// Position in the parsed source. See [`notebook::report_location`] for notebooks.
    pub location: LineColumn,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct FileIoError {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixWarning {
    pub path: PathBuf,
    pub rule: Option<&'static str>,
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for FixWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.path.display())?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        if let Some(rule) = self.rule {
            write!(f, ": [{rule}] {}", self.message)
        } else {
            write!(f, ": {}", self.message)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: PathBuf,
    pub original: String,
    pub fixed: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FixOutput {
    /// Write applied fixes to disk when `fix` is enabled.
    #[default]
    InPlace,
    /// Preview fixes in memory and collect `FileDiff` entries without writing to disk.
    Diff,
}

#[derive(Debug, Clone)]
pub struct CheckOptions {
    pub rule_set: RuleSet,
    pub min_severity: Severity,
    pub fix: bool,
    pub fix_output: FixOutput,
    pub unsafe_fixes: bool,
    pub capture_sources: bool,
    pub python: Option<PathBuf>,
    pub python_version: Option<PythonVersion>,
    pub type_check: TypeCheckMode,
    #[cfg(feature = "typed")]
    pub jobs: usize,
    pub config: Config,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            rule_set: RuleSet::default(),
            min_severity: Severity::Hint,
            fix: false,
            fix_output: FixOutput::InPlace,
            unsafe_fixes: false,
            capture_sources: false,
            python: None,
            python_version: None,
            type_check: TypeCheckMode::Auto,
            #[cfg(feature = "typed")]
            jobs: 0,
            config: Config::default(),
        }
    }
}

#[derive(Debug, Default)]
pub struct CheckSummary {
    pub comparison: Option<baseline::Comparison>,
    pub files_checked: usize,
    pub fixes_applied: usize,
    pub fix_counts: BTreeMap<&'static str, usize>,
    pub max_fixed_severity: Option<Severity>,
    pub diffs: Vec<FileDiff>,
    pub io_errors: Vec<FileIoError>,
    pub syntax_errors: Vec<SyntaxDiagnostic>,
    pub fix_warnings: Vec<FixWarning>,
    pub diagnostics: Vec<Diagnostic>,
    pub sources: FxHashMap<PathBuf, String>,
    pub notebooks: NotebookMaps,
}

#[derive(Debug, Default)]
pub struct FileCheckResult {
    pub io_error: Option<FileIoError>,
    pub syntax_error: Option<SyntaxDiagnostic>,
    pub fix_warnings: Vec<FixWarning>,
    pub diagnostics: Vec<Diagnostic>,
    pub fixes_applied: usize,
    pub fix_counts: BTreeMap<&'static str, usize>,
    pub max_fixed_severity: Option<Severity>,
    pub diff: Option<FileDiff>,
    pub source: Option<String>,
    pub notebook: Option<NotebookMap>,
    pub(crate) import_from_ranges: Option<Vec<TextRange>>,
    pub used_types: bool,
    checked_imports: bool,
}

pub fn collect_python_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let (files, errors) = collect_python_files_with_errors(paths)?;
    if let Some(err) = errors.into_iter().next() {
        anyhow::bail!("{}: {}", err.path.display(), err.message);
    }
    Ok(files)
}

pub fn collect_python_files_with_errors(
    paths: &[PathBuf],
) -> Result<(Vec<PathBuf>, Vec<FileIoError>)> {
    collect_python_files_with_config(paths, Config::shared_default())
}

fn python_file_types() -> Result<ignore::types::Types> {
    let mut types = TypesBuilder::new();
    types.add_defaults();
    types
        .add("ipynb", "*.[iI][pP][yY][nN][bB]")
        .context("failed to register the notebook file type")?;
    types.select("py");
    types.select("ipynb");
    types.build().context("failed to build Python file matcher")
}

pub fn collect_python_files_with_config(
    paths: &[PathBuf],
    config: &Config,
) -> Result<(Vec<PathBuf>, Vec<FileIoError>)> {
    let matcher = python_file_types()?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut io_errors = Vec::new();
    let mut seen_canonical: FxHashMap<PathBuf, usize> = FxHashMap::default();

    let mut push_unique = |path: PathBuf| {
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        match seen_canonical.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(files.len());
                files.push(path);
            }
            // Prefer the notebook spelling so per-file ignores apply in either argument order.
            Entry::Occupied(entry) => {
                let kept = &mut files[*entry.get()];
                if notebook::has_notebook_extension(&path)
                    && !notebook::has_notebook_extension(kept)
                {
                    *kept = path;
                }
            }
        }
    };

    for root in paths {
        if !root.exists() {
            io_errors.push(FileIoError {
                path: root.clone(),
                message: "path does not exist".to_string(),
            });
            continue;
        }
        if root.is_file() {
            push_unique(root.clone());
            continue;
        }
        let walk_config = config.clone();
        let walk_root = root.clone();
        let mut builder = WalkBuilder::new(root);
        builder.types(matcher.clone());
        builder.filter_entry(move |entry| {
            entry.depth() == 0
                || !walk_config.is_excluded_entry(
                    entry.path(),
                    &walk_root,
                    entry.file_type().is_some_and(|ft| ft.is_dir()),
                )
        });
        let walker = builder.build();
        for entry in walker {
            match entry {
                Ok(entry) => {
                    if entry.file_type().is_some_and(|ft| ft.is_file()) {
                        push_unique(entry.into_path());
                    }
                }
                Err(err) => {
                    io_errors.push(FileIoError {
                        path: root.clone(),
                        message: err.to_string(),
                    });
                }
            }
        }
    }
    files.sort();
    Ok((files, io_errors))
}

pub fn check_source(source: &str, path: &Path, rule_set: &RuleSet) -> FileCheckResult {
    check_source_with_resolved_rules(source, path, rule_set, Config::shared_default())
}

pub fn check_source_with_config(
    source: &str,
    path: &Path,
    rule_set: &RuleSet,
    config: &Config,
) -> FileCheckResult {
    let effective_rules = config.rule_set_for_path(rule_set, path);
    check_source_with_resolved_rules(source, path, effective_rules.as_ref(), config)
}

/// Checks an in-memory source buffer using `options`, honoring `min_severity`, `config`,
/// `capture_sources`, and in-memory `--fix` / `--diff` execution without ever writing to disk.
pub fn check_source_with_options(
    source: &str,
    path: &Path,
    options: &CheckOptions,
) -> FileCheckResult {
    check_one(path, options, || {
        check_cached_source(
            path,
            Cow::Borrowed(source),
            options,
            FixExecution::InMemory,
            &Session::new(options, &[]),
        )
    })
}

/// Check one editor buffer against the same snapshot used for its imports
/// and fix previews. The server runs this on its large-stack ty worker.
#[cfg(feature = "typed")]
pub fn check_open_document(
    source: &str,
    path: &Path,
    options: &CheckOptions,
    open: &types::overlay::BufferSource<'_>,
    workspace: Option<&Path>,
) -> FileCheckResult {
    let mut session = Session::new(options, &[]);
    session.engine.open = Some(open);
    if options.config.project_root().as_os_str().is_empty() {
        session.engine.repository = workspace;
    }
    check_cached_source(
        path,
        Cow::Borrowed(source),
        options,
        FixExecution::InMemory,
        &session,
    )
}

pub(crate) fn io_failure(path: &Path, message: String) -> FileCheckResult {
    FileCheckResult {
        io_error: Some(FileIoError {
            path: path.to_path_buf(),
            message,
        }),
        ..FileCheckResult::default()
    }
}

pub(crate) fn oversized_source(source: &str, path: &Path) -> Option<FileCheckResult> {
    (source.len() > u32::MAX as usize).then(|| {
        io_failure(
            path,
            "file exceeds maximum supported size (4 GiB)".to_string(),
        )
    })
}

/// Shared by all files in one check. Pure builds carry only the configuration.
struct Session<'a> {
    config: &'a Config,
    #[cfg(feature = "typed")]
    engine: types::engine::Engine<'a>,
}

impl<'a> Session<'a> {
    fn new(options: &'a CheckOptions, files: &'a [PathBuf]) -> Self {
        #[cfg(not(feature = "typed"))]
        let _ = files;
        Self {
            config: &options.config,
            #[cfg(feature = "typed")]
            engine: types::engine::Engine::new(Some(options), files),
        }
    }

    #[cfg(feature = "typed")]
    fn prepare_workspace(mut self, repository: Option<&'a Path>) -> Result<Self> {
        self.engine.repository = repository;
        self.engine.validate_architecture()?;
        Ok(self)
    }

    fn for_edits(&self) -> Self {
        Self {
            config: self.config,
            #[cfg(feature = "typed")]
            engine: self.engine.for_edits(),
        }
    }

    fn source(config: &'a Config) -> Self {
        Self {
            config,
            #[cfg(feature = "typed")]
            engine: types::engine::Engine::new(None, &[]),
        }
    }
}

fn check_one(
    path: &Path,
    options: &CheckOptions,
    check: impl FnOnce() -> FileCheckResult + Send,
) -> FileCheckResult {
    #[cfg(feature = "typed")]
    if options.needs_types() && options.jobs == 0 {
        return types::engine::install_single(check)
            .unwrap_or_else(|err| io_failure(path, err.to_string()));
    }
    in_pool(options, || Ok(check())).unwrap_or_else(|err| io_failure(path, err.to_string()))
}

fn in_pool<T: Send>(options: &CheckOptions, check: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    #[cfg(not(feature = "typed"))]
    let _ = options;
    #[cfg(feature = "typed")]
    if options.needs_types() {
        return types::engine::install(options.jobs, check)?;
    }
    check()
}

impl CheckOptions {
    pub fn needs_types(&self) -> bool {
        cfg!(feature = "typed")
            && self.type_check != TypeCheckMode::Off
            && !self.rule_set.type_packs().is_empty()
    }
}

fn check_source_with_resolved_rules(
    source: &str,
    path: &Path,
    rule_set: &RuleSet,
    config: &Config,
) -> FileCheckResult {
    let check = || check_buffer(source, path, rule_set, &Session::source(config));
    #[cfg(feature = "typed")]
    if !rule_set.type_packs().is_empty() {
        return types::engine::install_single(check)
            .unwrap_or_else(|err| io_failure(path, err.to_string()));
    }
    check()
}

fn check_buffer(
    source: &str,
    path: &Path,
    rules: &RuleSet,
    session: &Session<'_>,
) -> FileCheckResult {
    if notebook::is_notebook_path(path) {
        return notebook::check_notebook_source(source, path, rules, session, None);
    }
    check_python_source(source, path, rules, session)
}

fn check_python_source(
    source: &str,
    path: &Path,
    rule_set: &RuleSet,
    session: &Session<'_>,
) -> FileCheckResult {
    if let Some(failure) = oversized_source(source, path) {
        return failure;
    }
    #[cfg(feature = "typed")]
    let activation = session
        .engine
        .active(source, None, rule_set, path, session.config);
    #[cfg(feature = "typed")]
    if let Some(project_packs) = activation.typed {
        let mut result = session
            .engine
            .check(source, None, path, session.config, |mut input| {
                input.project_packs = project_packs;
                check_parsed_with_resolved_rules(input, source, path, rule_set, session.config)
            });
        result.used_types = true;
        return result;
    }
    #[cfg(test)]
    count_parse();
    let parsed = match parse_module(source) {
        Ok(parsed) => parsed,
        Err(err) => {
            let locator = LineIndex::from_source_text(source);
            let location = locator.line_column(err.location.start(), source);
            return FileCheckResult {
                syntax_error: Some(SyntaxDiagnostic {
                    path: path.to_path_buf(),
                    location,
                    message: err.error.to_string(),
                }),
                ..FileCheckResult::default()
            };
        }
    };

    let result = check_parsed_with_resolved_rules(
        ModuleInput {
            module: parsed.syntax(),
            project_packs: crate::registry::PackSet::default(),
            tokens: parsed.tokens(),
            #[cfg(feature = "typed")]
            typed: None,
        },
        source,
        path,
        rule_set,
        session.config,
    );
    #[cfg(feature = "typed")]
    let result = FileCheckResult {
        checked_imports: activation.checked_imports,
        ..result
    };
    result
}

fn check_parsed_with_resolved_rules<'a>(
    input: ModuleInput<'a>,
    source: &'a str,
    path: &'a Path,
    rule_set: &'a RuleSet,
    config: &'a Config,
) -> FileCheckResult {
    let module = input.module;
    let diagnostics = Checker::check_input(input, source, path, rule_set, config);
    let import_from_ranges = diagnostics
        .iter()
        .any(|diag| diag.fix.is_some())
        .then(|| collect_import_from_ranges_from_body(&module.body));

    FileCheckResult {
        diagnostics,
        import_from_ranges,
        ..FileCheckResult::default()
    }
}

pub(crate) fn filter_min_severity(
    mut result: FileCheckResult,
    min_severity: Severity,
) -> FileCheckResult {
    if min_severity != Severity::Hint {
        result
            .diagnostics
            .retain(|diag| diag.severity.meets(min_severity));
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixExecution {
    AllowDiskWrite,
    InMemory,
}

fn check_file_once(path: &Path, options: &CheckOptions, session: &Session<'_>) -> FileCheckResult {
    let initial_source = match fs::read_to_string(path) {
        Ok(src) => src,
        Err(err) => return io_failure(path, err.to_string()),
    };
    check_cached_source(
        path,
        Cow::Owned(initial_source),
        options,
        FixExecution::AllowDiskWrite,
        session,
    )
}

fn options_with_fresh_references(options: &CheckOptions) -> Cow<'_, CheckOptions> {
    if options
        .rule_set
        .is_enabled(&crate::rules::python::source_derived_name::RULE)
        && options.config.has_filesystem_reference_config()
    {
        let mut fresh = options.clone();
        fresh.config = options.config.with_fresh_references();
        Cow::Owned(fresh)
    } else {
        Cow::Borrowed(options)
    }
}

pub fn check_file(path: &Path, options: &CheckOptions) -> FileCheckResult {
    check_one(path, options, || check_file_inner(path, options))
}

fn check_file_inner(path: &Path, options: &CheckOptions) -> FileCheckResult {
    // Scope filesystem-derived references to this standalone `check_file` call so repeated calls
    // sharing one `CheckOptions` never observe stale references after fixes or directory changes.
    let run_options = options_with_fresh_references(options);

    let mut res = check_file_once(path, run_options.as_ref(), &Session::new(&run_options, &[]));
    // If `--fix` or `--diff` modified this file and it contributes to project references, re-check
    // with a fresh reference snapshot (overlaid from the in-memory diff in preview mode) so
    // diagnostics immediately reflect newly added `References`.
    let run_fixes = options.fix || options.fix_output == FixOutput::Diff;
    if run_fixes
        && res.fixes_applied > 0
        && res.io_error.is_none()
        && res.syntax_error.is_none()
        && options
            .rule_set
            .is_enabled(&crate::rules::python::source_derived_name::RULE)
        && options.config.has_docstring_reference_paths()
        && options.config.matches_name_path(path)
    {
        let ref_files = options.config.reference_python_files_map();
        let canon_key = references::canonical_or_lexical(path);
        if ref_files.contains_key(&canon_key) {
            let mut refreshed = options.clone();
            refreshed.fix = false;
            refreshed.fix_output = FixOutput::InPlace;
            refreshed.config = options.config.with_fresh_references();
            let mut next = if let Some(diff) = &res.diff {
                let mut overrides = FxHashMap::default();
                overrides.insert(canon_key, diff.fixed.as_str());
                refreshed
                    .config
                    .init_references_with_sources_map(&ref_files, &overrides);
                check_cached_source(
                    path,
                    Cow::Borrowed(&diff.fixed),
                    &refreshed,
                    FixExecution::InMemory,
                    &Session::new(&refreshed, &[]),
                )
            } else {
                check_file_once(path, &refreshed, &Session::new(&refreshed, &[]))
            };
            next.retain_fix_outcome(res);
            res = next;
        }
    }
    res
}

fn merge_severity(current: &mut Option<Severity>, candidate: Severity) {
    match current {
        Some(existing) if existing.meets(candidate) => {}
        _ => *current = Some(candidate),
    }
}

fn record_applied_fixes(
    counts: &mut BTreeMap<&'static str, usize>,
    max_severity: &mut Option<Severity>,
    records: &[AppliedFixRecord],
) {
    for record in records {
        *counts.entry(record.rule).or_insert(0) += 1;
        merge_severity(max_severity, record.severity);
    }
}

fn run_fix_loop_with_initial<F>(
    mut current_source: String,
    mut result: FileCheckResult,
    path: &Path,
    unsafe_fixes: bool,
    mut check: F,
) -> (String, FileCheckResult)
where
    F: FnMut(&str) -> FileCheckResult,
{
    if result.syntax_error.is_some() {
        return (current_source, result);
    }

    let mut total_applied = 0usize;
    let mut fix_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut max_fixed_severity: Option<Severity> = None;
    // Each warning is tracked alongside its diagnostic range (mapped across accepted edits) so
    // only fixes that actually apply or fail again on retry clear/refresh their prior warning.
    let mut tracked_warnings: Vec<(Option<TextRange>, FixWarning)> = Vec::new();

    for _ in 0..MAX_FIX_ITERATIONS {
        if result.diagnostics.is_empty() {
            break;
        }
        let pass = apply_fixes_with_edits(
            &current_source,
            &result.diagnostics,
            unsafe_fixes,
            result.import_from_ranges.as_deref(),
        );
        if pass.applied == 0 || pass.source == current_source {
            break;
        }
        // Single parse+check pass: if the combined pass introduces a syntax error, isolate and
        // skip only the offending fix(es) so valid fixes in the same pass still apply.
        let next = check(&pass.source);
        if let Some(err) = next.syntax_error {
            let isolated =
                isolate_valid_fixes(&current_source, path, &result, unsafe_fixes, &err.message);
            let mut resolved_keys: FxHashSet<(&'static str, TextRange)> =
                isolated.records.iter().map(|r| (r.rule, r.range)).collect();
            for (range, warning) in &isolated.warnings {
                if let (Some(r), Some(rule)) = (*range, warning.rule) {
                    resolved_keys.insert((rule, r));
                }
            }
            clear_resolved_warnings(&mut tracked_warnings, &resolved_keys);
            tracked_warnings.extend(isolated.warnings);
            if isolated.applied == 0 || isolated.source == current_source {
                break;
            }
            record_applied_fixes(&mut fix_counts, &mut max_fixed_severity, &isolated.records);
            remap_tracked_warnings(&mut tracked_warnings, &isolated.edits, &isolated.source);
            current_source = isolated.source;
            total_applied += isolated.applied;
            result = check(&current_source);
            if result.syntax_error.is_some() {
                break;
            }
            continue;
        }
        let applied_keys: FxHashSet<(&'static str, TextRange)> =
            pass.records.iter().map(|r| (r.rule, r.range)).collect();
        clear_resolved_warnings(&mut tracked_warnings, &applied_keys);
        record_applied_fixes(&mut fix_counts, &mut max_fixed_severity, &pass.records);
        remap_tracked_warnings(&mut tracked_warnings, &pass.edits, &pass.source);
        current_source = pass.source;
        total_applied += pass.applied;
        result = next;
    }

    result
        .fix_warnings
        .extend(tracked_warnings.into_iter().map(|(_, warning)| warning));
    if result.io_error.is_none() {
        result.fixes_applied = total_applied;
        result.fix_counts = fix_counts;
        result.max_fixed_severity = max_fixed_severity;
    }
    (current_source, result)
}

fn clear_resolved_warnings(
    tracked: &mut Vec<(Option<TextRange>, FixWarning)>,
    resolved_keys: &FxHashSet<(&'static str, TextRange)>,
) {
    tracked.retain(|(range, warning)| {
        !range.is_some_and(|r| {
            warning
                .rule
                .is_some_and(|rule| resolved_keys.contains(&(rule, r)))
        })
    });
}

fn remap_tracked_warnings(
    warnings: &mut [(Option<TextRange>, FixWarning)],
    applied_edits: &[Edit],
    next_source: &str,
) {
    if warnings.is_empty() || applied_edits.is_empty() {
        return;
    }
    let mut locator: Option<LineIndex> = None;
    for (range, warning) in warnings.iter_mut() {
        if let Some(current) = *range {
            *range = remap_range_after_edits(current, applied_edits);
            if let Some(remapped) = *range {
                let idx = locator.get_or_insert_with(|| LineIndex::from_source_text(next_source));
                warning.line = Some(idx.line_index(remapped.start()).get());
            }
        }
    }
}

fn edit_byte_delta(edit: &Edit) -> Option<isize> {
    let old_len = isize::try_from(edit.range().len().to_usize()).ok()?;
    let new_len = isize::try_from(edit.content().map_or(0, str::len)).ok()?;
    Some(new_len - old_len)
}

fn remap_range_after_edits(range: TextRange, applied_edits: &[Edit]) -> Option<TextRange> {
    let mut start = isize::try_from(range.start().to_usize()).ok()?;
    let mut end = isize::try_from(range.end().to_usize()).ok()?;
    for edit in applied_edits {
        if edit.end() <= range.start() {
            let delta = edit_byte_delta(edit)?;
            start += delta;
            end += delta;
        } else if edit.start() >= range.end() {
            break;
        } else if range.contains_range(edit.range()) {
            end += edit_byte_delta(edit)?;
        } else {
            return None;
        }
    }
    let new_start = TextSize::try_from(usize::try_from(start).ok()?).ok()?;
    let new_end = TextSize::try_from(usize::try_from(end).ok()?).ok()?;
    Some(TextRange::new(new_start, new_end))
}

fn is_fix_eligible(diag: &Diagnostic, unsafe_fixes: bool) -> bool {
    let required = if unsafe_fixes {
        ruff_diagnostics::Applicability::Unsafe
    } else {
        ruff_diagnostics::Applicability::Safe
    };
    diag.fix.as_ref().is_some_and(|fix| fix.applies(required))
}

struct IsolatedPass {
    source: String,
    applied: usize,
    edits: Vec<Edit>,
    records: Vec<AppliedFixRecord>,
    warnings: Vec<(Option<TextRange>, FixWarning)>,
}

fn isolate_valid_fixes(
    source: &str,
    path: &Path,
    result: &FileCheckResult,
    unsafe_fixes: bool,
    combined_error: &str,
) -> IsolatedPass {
    let eligible: Vec<&Diagnostic> = result
        .diagnostics
        .iter()
        .filter(|d| is_fix_eligible(d, unsafe_fixes))
        .collect();
    let import_from_ranges = result.import_from_ranges.as_deref();

    if eligible.len() == 1 {
        let diag = eligible[0];
        return IsolatedPass {
            source: source.to_string(),
            applied: 0,
            edits: Vec::new(),
            records: Vec::new(),
            warnings: vec![(
                Some(diag.range),
                FixWarning {
                    path: path.to_path_buf(),
                    rule: Some(diag.rule.id),
                    line: Some(diag.location.line.get()),
                    message: format!("skipped autofix (produced invalid Python: {combined_error})"),
                },
            )],
        };
    }

    let mut accepted: Vec<&Diagnostic> = Vec::with_capacity(eligible.len());
    let mut accepted_source = source.to_string();
    let mut accepted_count = 0usize;
    let mut accepted_edits = Vec::new();
    let mut accepted_records = Vec::new();
    let mut warnings = Vec::new();

    for &diag in &eligible {
        accepted.push(diag);
        let trial =
            apply_fixes_refs_with_edits(source, &accepted, unsafe_fixes, import_from_ranges);
        if trial.applied == accepted_count || trial.source == accepted_source {
            // Conflicted with an already-accepted fix or was a no-op duplicate in this pass.
            accepted.pop();
            continue;
        }
        match parse_module(&trial.source) {
            Ok(_) => {
                accepted_source = trial.source;
                accepted_count = trial.applied;
                accepted_edits = trial.edits;
                accepted_records = trial.records;
            }
            Err(err) => {
                accepted.pop();
                warnings.push((
                    Some(diag.range),
                    FixWarning {
                        path: path.to_path_buf(),
                        rule: Some(diag.rule.id),
                        line: Some(diag.location.line.get()),
                        message: format!(
                            "skipped autofix (produced invalid Python: {})",
                            err.error
                        ),
                    },
                ));
            }
        }
    }

    if accepted_count == 0 && warnings.is_empty() {
        warnings.push((
            None,
            FixWarning {
                path: path.to_path_buf(),
                rule: None,
                line: None,
                message: format!(
                    "skipped autofix pass (produced invalid Python: {combined_error})"
                ),
            },
        ));
    }

    IsolatedPass {
        source: accepted_source,
        applied: accepted_count,
        edits: accepted_edits,
        records: accepted_records,
        warnings,
    }
}

impl FileCheckResult {
    /// Import changes can enable a typed check even when this file stayed cold.
    #[must_use]
    pub fn depends_on_imports(&self) -> bool {
        self.used_types || self.checked_imports
    }

    /// A reference refresh rechecks the same final text without running autofix. Do not
    /// re-advertise notebook edits that validation rejected on that text.
    fn retain_fix_outcome(&mut self, previous: Self) {
        self.fixes_applied = previous.fixes_applied;
        self.fix_counts = previous.fix_counts;
        self.max_fixed_severity = previous.max_fixed_severity;
        self.fix_warnings = previous.fix_warnings;
        self.diff = previous.diff;
        if previous.notebook.is_some() && !self.fix_warnings.is_empty() {
            self.notebook = self.notebook.take().or(previous.notebook);
            // Match repeated identical aliases in report order, even when only one
            // occurrence has a comment that prevents its fix.
            let mut withheld = FxHashMap::<_, Vec<bool>>::default();
            for d in previous.diagnostics.iter().rev() {
                withheld
                    .entry((d.rule.id, d.range, d.message.as_str()))
                    .or_default()
                    .push(d.fix.is_none());
            }
            for diagnostic in &mut self.diagnostics {
                let key = (
                    diagnostic.rule.id,
                    diagnostic.range,
                    diagnostic.message.as_str(),
                );
                if withheld.get_mut(&key).and_then(Vec::pop) == Some(true) {
                    diagnostic.fix = None;
                }
            }
        }
    }
}

fn refresh_reference_diagnostics(
    results: Vec<(PathBuf, FileCheckResult)>,
    options: &CheckOptions,
    ref_files: Option<BTreeMap<PathBuf, references::ReferenceExtractFlags>>,
    pre_read: &FxHashMap<PathBuf, String>,
) -> Vec<(PathBuf, FileCheckResult)> {
    let run_fixes = options.fix || options.fix_output == FixOutput::Diff;
    if !run_fixes
        || !results.iter().any(|(_, res)| res.fixes_applied > 0)
        || !options
            .rule_set
            .is_enabled(&crate::rules::python::source_derived_name::RULE)
        || !options.config.has_docstring_reference_paths()
    {
        return results;
    }

    let ref_files = ref_files.unwrap_or_else(|| options.config.reference_python_files_map());
    let ref_file_modified = results.iter().any(|(path, res)| {
        res.fixes_applied > 0 && ref_files.contains_key(&references::canonical_or_lexical(path))
    });
    if !ref_file_modified {
        return results;
    }

    let mut refreshed = options.clone();
    refreshed.fix = false;
    refreshed.fix_output = FixOutput::InPlace;
    refreshed.config = options.config.with_fresh_references();

    let is_diff = options.fix_output == FixOutput::Diff;
    let refreshed_paths: Vec<PathBuf> = results
        .iter()
        .filter(|(path, prev)| {
            prev.io_error.is_none()
                && prev.syntax_error.is_none()
                && refreshed.config.matches_name_path(path)
        })
        .map(|(path, _)| path.clone())
        .collect();
    if refreshed_paths.is_empty() {
        return results;
    }
    let refreshed_cache = if is_diff {
        let mut overrides: FxHashMap<PathBuf, &str> = pre_read
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str()))
            .collect();
        for (path, res) in &results {
            if let Some(ref diff) = res.diff {
                overrides.insert(references::canonical_or_lexical(path), diff.fixed.as_str());
            }
        }
        refreshed
            .config
            .init_references_with_sources_map(&ref_files, &overrides);
        FxHashMap::default()
    } else {
        let (_, cache) = precollect_overlapping_references(&refreshed_paths, &refreshed);
        cache
    };

    let session = Session::new(&refreshed, &refreshed_paths);
    results
        .into_par_iter()
        .map(|(path, prev)| {
            if prev.io_error.is_some()
                || prev.syntax_error.is_some()
                || !refreshed.config.matches_name_path(&path)
            {
                return (path, prev);
            }
            let mut next = if let Some(diff) = &prev.diff {
                check_cached_source(
                    &path,
                    Cow::Borrowed(&diff.fixed),
                    &refreshed,
                    FixExecution::InMemory,
                    &Session::new(&refreshed, &[]),
                )
            } else {
                let cache = if is_diff { pre_read } else { &refreshed_cache };
                check_path_with_cache(&path, &refreshed, cache, &session)
            };
            next.retain_fix_outcome(prev);
            (path, next)
        })
        .collect()
}

// Keep the input spelling for diagnostics and config, but bind a staged edit
// to the physical file that supplied its bytes. Public previews keep their spelling.
fn stage_file(
    path: &Path,
    options: &CheckOptions,
    pre_read: &FxHashMap<PathBuf, String>,
    session: &Session<'_>,
) -> FileCheckResult {
    let target = match fs::canonicalize(path) {
        Ok(target) => target,
        Err(err) => return io_failure(path, err.to_string()),
    };
    let source = match pre_read.get(&target) {
        Some(text) => Cow::Borrowed(text.as_str()),
        None => match fs::read_to_string(&target) {
            Ok(text) => Cow::Owned(text),
            Err(err) => return io_failure(path, err.to_string()),
        },
    };
    let mut result = check_cached_source(path, source, options, FixExecution::InMemory, session);
    if let Some(diff) = &mut result.diff {
        diff.path = target;
    }
    result
}

pub fn check_paths(paths: &[PathBuf], options: &CheckOptions) -> Result<CheckSummary> {
    let (files, io_errors) = collect_python_files_with_config(paths, &options.config)?;
    #[cfg(feature = "typed")]
    if options.needs_types() && options.jobs == 0 && files.len() <= 1 {
        return types::engine::install_single(|| {
            check_collected_paths(paths, &files, io_errors, options)
        })?;
    }
    in_pool(options, || {
        check_collected_paths(paths, &files, io_errors, options)
    })
}

#[cfg_attr(
    not(feature = "typed"),
    expect(
        clippy::unnecessary_wraps,
        reason = "typed builds validate workspace architecture inside the pool"
    )
)]
fn check_collected_paths(
    paths: &[PathBuf],
    files: &[PathBuf],
    io_errors: Vec<FileIoError>,
    options: &CheckOptions,
) -> Result<CheckSummary> {
    #[cfg(not(feature = "typed"))]
    let _ = paths;
    // Scope reference collection to this run when filesystem-derived references (docstring paths
    // or `surname-directory`) are configured so consecutive `check_paths` calls sharing one
    // `CheckOptions` never observe stale references.
    let mut run_options = options_with_fresh_references(options);
    // Finish all reads against the same project before a worker can change
    // another target's imported module. Preview and commit use the same bytes.
    let stage_writes =
        options.needs_types() && options.fix && options.fix_output == FixOutput::InPlace;
    if stage_writes {
        run_options.to_mut().fix_output = FixOutput::Diff;
    }
    let (ref_files, pre_read) = precollect_overlapping_references(files, run_options.as_ref());
    #[cfg(feature = "typed")]
    let session = {
        let mut session = Session::new(&run_options, files);
        session.engine.explicit_roots = paths;
        session.prepare_workspace(None)?
    };
    #[cfg(not(feature = "typed"))]
    let session = Session::new(&run_options, files);
    let mut results: Vec<(PathBuf, FileCheckResult)> = files
        .par_iter()
        .map(|path| {
            let result = if stage_writes {
                stage_file(path, &run_options, &pre_read, &session)
            } else {
                check_path_with_cache(path, &run_options, &pre_read, &session)
            };
            (path.clone(), result)
        })
        .collect();

    if stage_writes {
        for (path, result) in &mut results {
            if let Some(diff) = result.diff.take()
                && let Err(err) = write_file_if_unchanged(
                    path,
                    &diff.fixed,
                    Some(&diff.original),
                    Some(&diff.path),
                )
            {
                *result = io_failure(path, format!("failed to write fixed file: {err}"));
            }
        }
    }

    // If `--fix` or `--diff` modified a file under `title-acronym-paths` or
    // `surname-reference-paths` (for example `python/citation-outside-references` adding a
    // `References` section), refresh the cached project references and re-check `name-paths`
    // files so the reported diagnostics reflect the post-fix workspace.
    let results = refresh_reference_diagnostics(results, options, ref_files, &pre_read);

    Ok(summarize(results, io_errors))
}

fn summarize(
    results: Vec<(PathBuf, FileCheckResult)>,
    mut io_errors: Vec<FileIoError>,
) -> CheckSummary {
    let mut summary = CheckSummary {
        files_checked: results.len(),
        ..CheckSummary::default()
    };

    for (path, result) in results {
        summary.fixes_applied += result.fixes_applied;
        for (rule, count) in result.fix_counts {
            *summary.fix_counts.entry(rule).or_insert(0) += count;
        }
        if let Some(sev) = result.max_fixed_severity {
            merge_severity(&mut summary.max_fixed_severity, sev);
        }
        if let Some(diff) = result.diff {
            summary.diffs.push(diff);
        }
        if let Some(err) = result.io_error {
            io_errors.push(err);
        }
        if let Some(err) = result.syntax_error {
            summary.syntax_errors.push(err);
        }
        summary.fix_warnings.extend(result.fix_warnings);
        if let Some(map) = result.notebook {
            summary.notebooks.insert(path.clone(), map);
        }
        if let Some(src) = result.source {
            summary.sources.insert(path, src);
        }
        summary.diagnostics.extend(result.diagnostics);
    }

    summary.diffs.sort_by(|a, b| a.path.cmp(&b.path));
    io_errors.sort_by(|a, b| a.path.cmp(&b.path).then(a.message.cmp(&b.message)));
    summary.io_errors = io_errors;
    summary
        .syntax_errors
        .sort_by(|a, b| a.path.cmp(&b.path).then(a.location.cmp(&b.location)));
    summary.fix_warnings.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.rule.cmp(&b.rule))
            .then(a.message.cmp(&b.message))
    });
    summary.diagnostics.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.location.cmp(&b.location))
            .then(a.rule.id.cmp(b.rule.id))
    });

    summary
}

/// Persists `contents` via a same-directory temporary file (created `0600` on Unix before any
/// bytes are written) and atomic `rename`, preserving existing permissions and refusing read-only
/// targets so a partial or failed write (e.g., `EFBIG` / `ENOSPC`) never truncates or corrupts
/// the original file on disk. Note: atomic replace-by-rename breaks existing hard links, matching
/// standard editor/formatter semantics.
fn write_file_if_unchanged(
    path: &Path,
    contents: &str,
    original: Option<&str>,
    expected_path: Option<&Path>,
) -> std::io::Result<()> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    // Replace the target in its own directory, leaving any symlinks intact.
    let path = fs::canonicalize(path)?;
    if expected_path.is_some_and(|expected| expected != path) {
        return Err(std::io::Error::other(
            "file changed during analysis, refusing to overwrite a different target",
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path has no parent directory",
        )
    })?;
    let existing_perms = fs::metadata(&path)?.permissions();
    if existing_perms.readonly() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to overwrite read-only file",
        ));
    }
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent, pid, &TMP_COUNTER)?;

    let write_result = (|| -> std::io::Result<()> {
        tmp_file.write_all(contents.as_bytes())?;
        tmp_file.flush()?;
        tmp_file.set_permissions(existing_perms)?;
        if let Some(original) = original
            && fs::read(&path)? != original.as_bytes()
        {
            return Err(std::io::Error::other(
                "file changed during analysis, refusing to overwrite",
            ));
        }
        Ok(())
    })();
    drop(tmp_file);

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

fn create_unique_temp_file(
    parent: &Path,
    pid: u32,
    counter: &AtomicU64,
) -> std::io::Result<(PathBuf, fs::File)> {
    let mut last_err = None;
    for _ in 0..64 {
        let seq = counter.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".xpx-fix-tmp-{pid}-{seq}"));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique temporary file for atomic write",
        )
    }))
}

fn check_cached_source(
    path: &Path,
    source: Cow<'_, str>,
    options: &CheckOptions,
    execution: FixExecution,
    session: &Session<'_>,
) -> FileCheckResult {
    if notebook::is_notebook_path(path) {
        let mut result = notebook::check_notebook_with_options(&source, path, options, session);
        if execution == FixExecution::AllowDiskWrite
            && options.fix_output == FixOutput::InPlace
            && let Some(diff) = result.diff.take()
            && let Err(err) = write_file_if_unchanged(path, &diff.fixed, Some(&diff.original), None)
        {
            return io_failure(path, format!("failed to write fixed notebook: {err}"));
        }
        return result;
    }

    let effective_rules = options.config.rule_set_for_path(&options.rule_set, path);
    let initial = filter_min_severity(
        check_python_source(&source, path, effective_rules.as_ref(), session),
        options.min_severity,
    );

    let is_diff = options.fix_output == FixOutput::Diff;
    let run_fixes = options.fix || is_diff;
    let has_eligible = initial.syntax_error.is_none()
        && initial
            .diagnostics
            .iter()
            .any(|diag| is_fix_eligible(diag, options.unsafe_fixes));

    if !run_fixes || !has_eligible {
        let mut res = initial;
        if options.capture_sources && !res.diagnostics.is_empty() {
            res.source = Some(source.into_owned());
        }
        return res;
    }

    let preview_only = is_diff || execution == FixExecution::InMemory;
    let original_for_diff =
        (preview_only || options.needs_types()).then(|| source.as_ref().to_owned());

    let edits = &mut session.for_edits();
    let (final_source, mut res) = run_fix_loop_with_initial(
        source.into_owned(),
        initial,
        path,
        options.unsafe_fixes,
        |src| {
            #[cfg(feature = "typed")]
            if let Err(err) = edits
                .engine
                .update(src, &ruff_diagnostics::SourceMap::default())
            {
                return io_failure(path, err.message);
            }
            filter_min_severity(
                check_python_source(src, path, effective_rules.as_ref(), edits),
                options.min_severity,
            )
        },
    );

    if res.io_error.is_some() {
        return res;
    }
    if preview_only {
        if options.capture_sources && !res.diagnostics.is_empty() {
            res.source = Some(final_source.clone());
        }
        if let Some(original) = original_for_diff
            && res.fixes_applied > 0
            && final_source != original
        {
            res.diff = Some(FileDiff {
                path: path.to_path_buf(),
                original,
                fixed: final_source,
            });
        } else if res.fixes_applied > 0 {
            // Fixes converged back to the original bytes; no diff would be written.
            res.fixes_applied = 0;
            res.fix_counts.clear();
            res.max_fixed_severity = None;
        }
    } else {
        if res.fixes_applied > 0
            && let Err(err) =
                write_file_if_unchanged(path, &final_source, original_for_diff.as_deref(), None)
        {
            return io_failure(path, format!("failed to write fixed file: {err}"));
        }
        if options.capture_sources && !res.diagnostics.is_empty() {
            res.source = Some(final_source);
        }
    }
    res
}

fn check_path_with_cache(
    path: &Path,
    options: &CheckOptions,
    pre_read: &FxHashMap<PathBuf, String>,
    session: &Session<'_>,
) -> FileCheckResult {
    let cached = (!pre_read.is_empty())
        .then(|| references::canonical_or_lexical(path))
        .and_then(|key| pre_read.get(&key));

    match cached {
        Some(source) => check_cached_source(
            path,
            Cow::Borrowed(source),
            options,
            FixExecution::AllowDiskWrite,
            session,
        ),
        None => check_file_once(path, options, session),
    }
}

/// Read overlapping files that appear in both `files` and `[references]` docstring paths once,
/// seeding project-wide reference extraction via Ruff's streaming lexer (without retaining full
/// ASTs or reparsing overlapping files).
fn precollect_overlapping_references(
    files: &[PathBuf],
    options: &CheckOptions,
) -> (
    Option<BTreeMap<PathBuf, references::ReferenceExtractFlags>>,
    FxHashMap<PathBuf, String>,
) {
    if !options
        .rule_set
        .is_enabled(&crate::rules::python::source_derived_name::RULE)
        || !options.config.has_docstring_reference_paths()
        || options.config.is_references_initialized()
        || !files.iter().any(|p| options.config.matches_name_path(p))
    {
        return (None, FxHashMap::default());
    }

    let ref_files = options.config.reference_python_files_map();
    let overlapping: Vec<PathBuf> = files
        .iter()
        .filter_map(|path| {
            let key = fs::canonicalize(path).ok()?;
            ref_files.contains_key(&key).then_some(key)
        })
        .collect();

    let read_file = |path: PathBuf| -> Option<(PathBuf, String)> {
        let meta = fs::metadata(&path).ok()?;
        if meta.len() > u64::from(u32::MAX) {
            return None;
        }
        let source = fs::read_to_string(&path).ok()?;
        u32::try_from(source.len())
            .is_ok()
            .then_some((path, source))
    };

    let entries: Vec<(PathBuf, String)> =
        if overlapping.len() > 1 && rayon::current_thread_index().is_none() {
            overlapping.into_par_iter().filter_map(read_file).collect()
        } else {
            overlapping.into_iter().filter_map(read_file).collect()
        };

    let cached: FxHashMap<PathBuf, String> = entries.into_iter().collect();
    let borrowed: FxHashMap<PathBuf, &str> = cached
        .iter()
        .map(|(path, src)| (path.clone(), src.as_str()))
        .collect();
    options
        .config
        .init_references_with_sources_map(&ref_files, &borrowed);
    (Some(ref_files), cached)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_fix_loop<F>(
        current_source: String,
        path: &Path,
        unsafe_fixes: bool,
        mut check: F,
    ) -> (String, FileCheckResult)
    where
        F: FnMut(&str) -> FileCheckResult,
    {
        let initial = check(&current_source);
        run_fix_loop_with_initial(current_source, initial, path, unsafe_fixes, check)
    }

    #[test]
    fn pure_selection_parses_once_without_evidence() {
        let before = PARSES.get();
        let rules = RuleSet::from_selectors(&["scipy/ckdtree".into()], &[]).expect("pure rule");
        let result = check_source(
            "import scipy.spatial\nscipy.spatial.cKDTree(points)\n",
            Path::new("one.py"),
            &rules,
        );
        assert_eq!(PARSES.get() - before, 1);
        assert_eq!(result.diagnostics.len(), 1);
        assert!(result.diagnostics[0].evidence.is_empty());
    }

    #[test]
    fn pure_fact_uses_the_matched_argument_without_another_parse() {
        let source = "import polars as pl\npl.DataFrame([[1, 2]], schema=['x', 'y'])\n";
        let rules = RuleSet::from_selectors(&["polars/polars-dataframe-orient".into()], &[])
            .expect("pure rule");
        let before = PARSES.get();
        let result = check_source(source, Path::new("one.py"), &rules);
        assert_eq!(PARSES.get() - before, 1);
        let [diagnostic] = result.diagnostics.as_slice() else {
            panic!("{result:?}")
        };
        let [evidence] = diagnostic.evidence.as_slice() else {
            panic!("{diagnostic:?}")
        };
        assert_eq!(&source[evidence.range], "[[1, 2]]");
        assert_eq!(
            evidence.fact.to_string(),
            "Data is a nonempty list of lists"
        );
    }

    #[test]
    fn pure_fact_cites_the_receiver_constructor() {
        let source = "import cvxpy as cp\np = cp.Problem(objective)\nif p.solve(): pass\n";
        let rules = RuleSet::from_selectors(&["cvxpy/solve-result-as-status".into()], &[]).unwrap();
        let result = check_source(source, Path::new("one.py"), &rules);
        let diagnostic = &result.diagnostics[0];
        assert_eq!(&source[diagnostic.range], "p.solve()");
        assert_eq!(
            &source[diagnostic.evidence[0].range],
            "cp.Problem(objective)"
        );
    }

    #[test]
    fn reports_syntax_error_with_location() {
        let result = check_source(
            "x = 1\ndef broken(:\n    pass\n",
            Path::new("broken.py"),
            &RuleSet::default(),
        );
        let err = result.syntax_error.expect("invalid python should error");
        assert_eq!(err.location.line.get(), 2);
    }

    #[test]
    fn skips_inactive_packs_when_library_not_imported() {
        let parsed =
            parse_module("from .arch import arch_model\nres = arch_model(y)\n").expect("valid");
        let imported = semantic_driver::collect_imported_modules(&parsed.syntax().body);
        let active = RuleSet::default().active_packs(&imported);
        assert!(
            !active.contains(crate::registry::Pack::Arch),
            "relative import must not activate external packs"
        );
    }

    fn synthetic_check(
        src: &str,
        path: &Path,
        build: impl FnOnce(&str) -> Vec<Diagnostic>,
    ) -> FileCheckResult {
        if let Err(err) = parse_module(src) {
            let locator = LineIndex::from_source_text(src);
            return FileCheckResult {
                syntax_error: Some(SyntaxDiagnostic {
                    path: path.to_path_buf(),
                    location: locator.line_column(err.location.start(), src),
                    message: err.error.to_string(),
                }),
                ..FileCheckResult::default()
            };
        }
        FileCheckResult {
            diagnostics: build(src),
            ..FileCheckResult::default()
        }
    }

    fn synthetic_diag(
        path: &Path,
        line: usize,
        range: ruff_text_size::TextRange,
        replacement: &str,
    ) -> Diagnostic {
        use ruff_diagnostics::{Edit, Fix};
        use ruff_source_file::OneIndexed;
        let rule = &crate::rules::arch::reindex_is_default::RULE;
        let edit = if replacement.is_empty() {
            Edit::range_deletion(range)
        } else {
            Edit::range_replacement(replacement.to_string(), range)
        };
        Diagnostic {
            impact: None,
            evidence: Vec::new(),
            rule,
            severity: rule.severity,
            path: path.to_path_buf(),
            range,
            location: LineColumn {
                line: OneIndexed::new(line).expect("non-zero"),
                column: OneIndexed::MIN,
            },
            message: "synthetic".to_string(),
            fix: Some(Fix::safe_edit(edit)),
        }
    }

    #[test]
    fn failed_recheck_does_not_count_unwritten_fixes() {
        let path = Path::new("edited.py");
        let (_, result) = run_fix_loop("a = 1".into(), path, false, |src| {
            if src == "a = 1" {
                synthetic_check(src, path, |_| {
                    vec![synthetic_diag(
                        path,
                        1,
                        TextRange::new(0.into(), 5.into()),
                        "a = 2",
                    )]
                })
            } else {
                io_failure(path, "failed recheck".into())
            }
        });
        assert!(result.io_error.is_some());
        assert_eq!(result.fixes_applied, 0);
        assert!(result.fix_counts.is_empty());
        assert!(result.max_fixed_severity.is_none());
    }

    #[test]
    fn fix_loop_isolates_invalid_fix_and_preserves_valid_fixes_in_same_pass() {
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("partial.py");
        let initial = "a = 1\nb = 2\nc = 3\n".to_string();
        let rule = &crate::rules::arch::reindex_is_default::RULE;

        let (final_src, res) = run_fix_loop(initial, path, false, |src| {
            synthetic_check(src, path, |src| {
                let mut diags = Vec::new();
                if let Some(pos) = src.find("a = 1\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(s, s + TextSize::from(5)),
                        "a = 10",
                    ));
                }
                if let Some(pos) = src.find("b = 2\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        2,
                        TextRange::new(s, s + TextSize::from(5)),
                        "b = (invalid syntax",
                    ));
                }
                if let Some(pos) = src.find("c = 3\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        3,
                        TextRange::new(s, s + TextSize::from(5)),
                        "c = 30",
                    ));
                }
                diags
            })
        });

        assert!(res.syntax_error.is_none());
        assert_eq!(final_src, "a = 10\nb = 2\nc = 30\n");
        assert_eq!(res.fixes_applied, 2);
        assert_eq!(res.diagnostics.len(), 1);
        assert_eq!(res.diagnostics[0].location.line.get(), 2);
        assert_eq!(res.fix_warnings.len(), 1);
        assert_eq!(res.fix_warnings[0].path, path);
        assert_eq!(res.fix_warnings[0].rule, Some(rule.id));
        assert_eq!(res.fix_warnings[0].line, Some(2));
        assert!(res.fix_warnings[0].message.contains("invalid Python"));
    }

    #[test]
    fn fix_loop_records_warning_when_sole_fix_produces_invalid_syntax() {
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("sole_bad.py");
        let initial = "x = 1\n".to_string();
        let rule = &crate::rules::arch::reindex_is_default::RULE;

        let (final_src, res) = run_fix_loop(initial.clone(), path, false, |src| {
            synthetic_check(src, path, |_| {
                vec![synthetic_diag(
                    path,
                    1,
                    TextRange::new(TextSize::from(0), TextSize::from(5)),
                    "def broken(:",
                )]
            })
        });

        assert_eq!(final_src, initial);
        assert_eq!(res.fixes_applied, 0);
        assert!(res.syntax_error.is_none());
        assert_eq!(res.fix_warnings.len(), 1);
        assert_eq!(res.fix_warnings[0].rule, Some(rule.id));
        assert_eq!(res.fix_warnings[0].line, Some(1));
    }

    #[test]
    fn fix_loop_remaps_nested_edits_inside_warning_range() {
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("nested.py");
        let (src_ok, res_ok) = run_fix_loop("x = f(1)\n".to_string(), path, false, |src| {
            synthetic_check(src, path, |src| {
                let mut diags = Vec::new();
                if let Some(pos) = src.find("f(1)") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(s, s + TextSize::from(4)),
                        "g((broken",
                    ));
                    let inner_s = s + TextSize::from(2);
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(inner_s, inner_s + TextSize::from(1)),
                        "10",
                    ));
                } else if let Some(pos) = src.find("f(10)") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(s, s + TextSize::from(5)),
                        "g(10)",
                    ));
                }
                diags
            })
        });
        assert_eq!(src_ok, "x = g(10)\n");
        assert_eq!(res_ok.fixes_applied, 2);
        assert_eq!(res_ok.fix_warnings, Vec::new());
    }

    #[test]
    fn fix_loop_updates_lines_and_keeps_conflict_skipped_warnings() {
        use ruff_diagnostics::IsolationLevel;
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("shift.py");
        let grouped = |line: usize, range: TextRange, replacement: &str| {
            let mut diag = synthetic_diag(path, line, range, replacement);
            diag.fix = diag.fix.map(|f| f.isolate(IsolationLevel::Group(9)));
            diag
        };
        let (src_shift, res_shift) =
            run_fix_loop("a = 1\nb = 2\nc = 3\n".to_string(), path, false, |src| {
                synthetic_check(src, path, |src| {
                    let mut diags = Vec::new();
                    if let Some(pos) = src.find("a = 1\n") {
                        let s = TextSize::try_from(pos).expect("offset");
                        diags.push(synthetic_diag(
                            path,
                            1,
                            TextRange::new(s, s + TextSize::from(5)),
                            "import os\na = 10",
                        ));
                    }
                    if src.contains("a = 1\n")
                        && let Some(pos) = src.find("b = 2\n")
                    {
                        let s = TextSize::try_from(pos).expect("offset");
                        diags.push(grouped(
                            2,
                            TextRange::new(s, s + TextSize::from(5)),
                            "b = (broken",
                        ));
                    } else if src.contains("c = 3\n")
                        && let Some(pos) = src.find("c = 3\n")
                    {
                        let s = TextSize::try_from(pos).expect("offset");
                        diags.push(grouped(
                            4,
                            TextRange::new(s, s + TextSize::from(5)),
                            "c = 30",
                        ));
                        // Still present on pass 2, but loses isolation group 9 to `c = 30` and
                        // then vanishes on pass 3 — its warning must NOT be erased on pass 2.
                        if let Some(b_pos) = src.find("b = 2\n") {
                            let bs = TextSize::try_from(b_pos).expect("offset");
                            diags.push(grouped(
                                3,
                                TextRange::new(bs, bs + TextSize::from(5)),
                                "b = (broken",
                            ));
                        }
                    }
                    diags
                })
            });
        assert_eq!(src_shift, "import os\na = 10\nb = 2\nc = 30\n");
        assert_eq!(res_shift.fixes_applied, 2);
        assert_eq!(res_shift.fix_warnings.len(), 1);
        assert_eq!(res_shift.fix_warnings[0].line, Some(3));
    }

    #[test]
    fn fix_loop_preserves_multiple_same_rule_warnings_and_clears_resolved_ones() {
        use ruff_text_size::{TextRange, TextSize};

        // Two broken fixes from the same rule with identical parse errors: `a = 1` disappears
        // after `b = 2` is fixed while `c = 3` is retried and fails again. Both warnings must
        // survive with accurate lines.
        let path = Path::new("multi_bad.py");
        let initial = "a = 1\nb = 2\nc = 3\n".to_string();
        let (final_src, res) = run_fix_loop(initial, path, false, |src| {
            synthetic_check(src, path, |src| {
                let mut diags = Vec::new();
                if src.contains("b = 2\n")
                    && let Some(pos) = src.find("a = 1\n")
                {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(s, s + TextSize::from(5)),
                        "def broken(:",
                    ));
                }
                if let Some(pos) = src.find("b = 2\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        2,
                        TextRange::new(s, s + TextSize::from(5)),
                        "b = 20",
                    ));
                }
                if let Some(pos) = src.find("c = 3\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        3,
                        TextRange::new(s, s + TextSize::from(5)),
                        "def broken(:",
                    ));
                }
                diags
            })
        });
        assert_eq!(final_src, "a = 1\nb = 20\nc = 3\n");
        assert_eq!(res.fixes_applied, 1);
        let warning_lines: Vec<Option<usize>> = res.fix_warnings.iter().map(|w| w.line).collect();
        assert_eq!(warning_lines, vec![Some(1), Some(3)]);

        // Two deletions valid individually (with `pass` on second pass) but invalid together on
        // pass 1: pass 1 applies the first and skips the second; pass 2 replaces the second with
        // `pass`, clearing the stale warning.
        let path2 = Path::new("empty_block.py");
        let initial2 = "if cond:\n    a = 1\n    b = 2\n".to_string();
        let (final_src2, res2) = run_fix_loop(initial2, path2, false, |src| {
            synthetic_check(src, path2, |src| {
                let mut diags = Vec::new();
                let has_a = src.find("    a = 1\n");
                let has_b = src.find("    b = 2\n");
                if let Some(pos) = has_a {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path2,
                        2,
                        TextRange::new(s, s + TextSize::from(10)),
                        "",
                    ));
                }
                if let Some(pos) = has_b {
                    let s = TextSize::try_from(pos).expect("offset");
                    // On pass 1 (when `a = 1` still exists), deleting `b = 2` together with
                    // `a = 1` empties the `if` block; on pass 2 (sole remaining stmt), it writes
                    // `pass` cleanly.
                    let repl = if has_a.is_some() { "" } else { "    pass\n" };
                    diags.push(synthetic_diag(
                        path2,
                        3,
                        TextRange::new(s, s + TextSize::from(10)),
                        repl,
                    ));
                }
                diags
            })
        });
        assert_eq!(final_src2, "if cond:\n    pass\n");
        assert_eq!(res2.fixes_applied, 2);
        assert!(res2.diagnostics.is_empty());
        assert_eq!(res2.fix_warnings, Vec::new());
    }
}
