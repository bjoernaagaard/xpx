//! Jupyter notebook (`.ipynb`) analysis built on `ruff_notebook`.
//!
//! All Python code cells are checked as one module, so imports in an early cell activate packs and
//! resolve aliases in later cells. Diagnostics keep offsets into that concatenated source, and
//! [`NotebookMap`] translates them to cell coordinates when they are rendered.

use std::fmt;
use std::path::{Path, PathBuf};

use ruff_notebook::{Cell, CellOffsets, Notebook, NotebookError, NotebookIndex, RawNotebook};
use ruff_python_parser::{Mode, ParseOptions, parse_cells_unchecked};
use ruff_source_file::{LineColumn, LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::FxHashMap;

use crate::config::Config;
use crate::diagnostic::{Diagnostic, apply_fixes_with_edits};
use crate::edits::source_map;
use crate::registry::RuleSet;
use crate::suppression::UNUSED_SUPPRESSION_RULE;
use crate::{
    CheckOptions, FileCheckResult, FileDiff, FixOutput, FixWarning, MAX_FIX_ITERATIONS,
    SyntaxDiagnostic, check_parsed_with_resolved_rules, filter_min_severity, io_failure,
    is_fix_eligible, oversized_source, record_applied_fixes,
};

/// Notebook coordinate maps for every checked notebook with something to report.
pub type NotebookMaps = FxHashMap<PathBuf, NotebookMap>;

/// Rules that assume the file can be imported. `python/import-side-effect` already exempts scripts
/// exported from notebooks, which it recognizes by their `# %%` and `# In[1]:` markers.
const IMPORTABLE_MODULE_RULES: &[&str] = &[
    crate::rules::python::import_side_effect::RULE.id,
    crate::rules::python::vague_module_name::RULE.id,
];

/// Returns `true` if `path`, or the file it links to, has an `.ipynb` extension in any case.
pub(crate) fn is_notebook_path(path: &Path) -> bool {
    let has_notebook_extension = |candidate: &Path| {
        candidate
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
    };
    has_notebook_extension(path)
        || (path.is_symlink()
            && std::fs::canonicalize(path).is_ok_and(|target| has_notebook_extension(&target)))
}

/// Maps positions in a notebook's concatenated source to its cells.
#[derive(Debug, Clone)]
pub struct NotebookMap {
    index: NotebookIndex,
    cell_offsets: CellOffsets,
    /// IDs stored in the file, by zero-based position among all cells.
    cell_ids: Vec<Option<String>>,
}

impl NotebookMap {
    fn new(notebook: &Notebook) -> Self {
        Self {
            index: notebook.index().clone(),
            cell_offsets: notebook.cell_offsets().clone(),
            cell_ids: Vec::new(),
        }
    }

    /// Range of the cell containing `offset` in the concatenated source, without the newline that
    /// `ruff_notebook` adds between cells. Offsets past the last cell belong to the last cell.
    pub(crate) fn cell_range(&self, offset: TextSize) -> Option<TextRange> {
        self.cell_offsets
            .content_ranges()
            .find(|range| range.contains_inclusive(offset))
            .or_else(|| self.cell_offsets.content_ranges().last())
    }

    /// Restrict `range` to the cell it starts in, so both ends translate to the same cell.
    fn clamp_to_cell(&self, range: TextRange) -> TextRange {
        self.cell_range(range.start()).map_or(range, |cell| {
            TextRange::new(range.start().min(cell.end()), range.end().min(cell.end()))
        })
    }

    fn locate(&self, location: LineColumn) -> ReportLocation<'_> {
        let cell = self.index.cell(location.line).unwrap_or(OneIndexed::MIN);
        ReportLocation {
            cell: Some(cell),
            cell_id: self
                .cell_ids
                .get(cell.to_zero_indexed())
                .and_then(Option::as_deref),
            location: self.index.translate_line_column(&location),
        }
    }
}

/// Position to show to users: a line and column in a file, or in one cell of a notebook.
///
/// Displays as `line:column` or `cell N:line:column`.
#[derive(Debug, Clone, Copy)]
pub struct ReportLocation<'a> {
    /// 1-based position among all cells of the notebook, including Markdown cells.
    pub cell: Option<OneIndexed>,
    pub cell_id: Option<&'a str>,
    pub location: LineColumn,
}

impl fmt::Display for ReportLocation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(cell) = self.cell {
            write!(f, "cell {cell}:")?;
        }
        write!(f, "{}:{}", self.location.line, self.location.column)
    }
}

/// Resolve a stored diagnostic or syntax error `location` to the position to show for `path`.
pub fn report_location<'a>(
    notebooks: &'a NotebookMaps,
    path: &Path,
    location: LineColumn,
) -> ReportLocation<'a> {
    notebooks.get(path).map_or(
        ReportLocation {
            cell: None,
            cell_id: None,
            location,
        },
        |map| map.locate(location),
    )
}

/// Parse notebook JSON and collect the cell IDs that are present in the file.
///
/// The IDs are read first because `Notebook` generates missing ones for nbformat 4.5 and later.
fn parse_notebook(source: &str) -> Result<(Notebook, Vec<Option<String>>), NotebookError> {
    let Ok(raw) = serde_json::from_str::<RawNotebook>(source) else {
        // Let `ruff_notebook` classify the failure as invalid JSON or an invalid schema.
        return Notebook::from_source_code(source).map(|notebook| (notebook, Vec::new()));
    };
    let cell_ids = raw
        .cells
        .iter()
        .map(|cell| match cell {
            Cell::Code(cell) => cell.id.clone(),
            Cell::Markdown(cell) => cell.id.clone(),
            Cell::Raw(cell) => cell.id.clone(),
        })
        .collect();
    let notebook = Notebook::from_raw_notebook(raw, source.ends_with('\n'))?;
    Ok((notebook, cell_ids))
}

/// Unused suppression messages name a line of the concatenated source. Name the cell line instead.
fn use_cell_line_in_message(diagnostic: &mut Diagnostic, map: &NotebookMap) {
    if diagnostic.rule.id != UNUSED_SUPPRESSION_RULE.id {
        return;
    }
    let suffix = format!(" on line {}.", diagnostic.location.line);
    if let Some(prefix) = diagnostic.message.strip_suffix(&suffix) {
        let line = map.locate(diagnostic.location).location.line;
        diagnostic.message = format!("{prefix} on line {line}.");
    }
}

/// Keep fixes atomic. An alias rename or import insertion may affect another cell even
/// when no individual edit spans the synthetic separator.
fn restrict_to_cell(result: &mut FileCheckResult, map: &NotebookMap, fixing: Option<bool>) {
    for diagnostic in &mut result.diagnostics {
        let cell = map.cell_range(diagnostic.range.start());
        if let Some(fix) = &diagnostic.fix
            && !cell.is_some_and(|range| {
                range.contains_range(diagnostic.range)
                    && fix
                        .edits()
                        .iter()
                        .all(|edit| range.contains_range(edit.range()))
            })
        {
            if fixing.is_some_and(|unsafe_fixes| is_fix_eligible(diagnostic, unsafe_fixes)) {
                result.fix_warnings.push(FixWarning {
                    path: diagnostic.path.clone(),
                    rule: Some(diagnostic.rule.id),
                    line: Some(diagnostic.location.line.get()),
                    message: "skipped autofix outside a single code cell".to_string(),
                });
            }
            diagnostic.fix = None;
        }
        diagnostic.range = map.clamp_to_cell(diagnostic.range);
        use_cell_line_in_message(diagnostic, map);
    }
}

fn check_cells(
    notebook: &Notebook,
    path: &Path,
    rules: &RuleSet,
    config: &Config,
    options: Option<&CheckOptions>,
) -> FileCheckResult {
    let code = notebook.source_code();
    let map = NotebookMap::new(notebook);
    // Ruff parses each cell independently and combines the results for cross-cell resolution.
    let parsed = parse_cells_unchecked(
        code,
        notebook.cell_offsets().content_ranges(),
        &ParseOptions::from(Mode::Ipython),
    );
    if let Some(err) = parsed.errors().first() {
        let offset = map.clamp_to_cell(err.location).start();
        return FileCheckResult {
            syntax_error: Some(SyntaxDiagnostic {
                path: path.to_path_buf(),
                location: LineIndex::from_source_text(code).line_column(offset, code),
                message: err.error.to_string(),
            }),
            notebook: Some(map),
            ..FileCheckResult::default()
        };
    }

    let mut result = check_parsed_with_resolved_rules(&parsed, code, path, rules, config);
    if let Some(options) = options {
        result = filter_min_severity(result, options.min_severity);
    }
    let fixing = options.filter(|o| o.fix || o.fix_output == FixOutput::Diff);
    restrict_to_cell(&mut result, &map, fixing.map(|o| o.unsafe_fixes));
    result.notebook = Some(map);
    result
}

/// Report a rejected pass against the original cell, even if earlier passes shifted its rows.
fn rollback(initial: &mut FileCheckResult, notebook: &Notebook, error: SyntaxDiagnostic) {
    let cell = notebook.index().cell(error.location.line);
    let Some(map) = initial.notebook.as_ref() else {
        return;
    };
    // Do not suggest a rejected edit again in the residual diagnostic or JSON.
    let mut findings = initial
        .diagnostics
        .iter_mut()
        .filter(|d| d.fix.is_some() && map.index.cell(d.location.line) == cell);
    let first = findings.next();
    let only = first.filter(|_| findings.next().is_none());
    let rule = only.as_ref().map(|d| d.rule.id);
    let line = only
        .map(|d| {
            d.fix = None;
            d.location.line
        })
        .or_else(|| {
            map.index
                .iter()
                .find(|start| Some(start.cell_index()) == cell)
                .map(|start| start.start_row())
        });
    initial.fix_warnings.push(FixWarning {
        path: error.path,
        rule,
        line: line.map(OneIndexed::get),
        message: format!(
            "skipped notebook autofixes (produced invalid IPython: {})",
            error.message
        ),
    });
}

fn fix_notebook(
    notebook: &mut Notebook,
    source: &str,
    path: &Path,
    rules: &RuleSet,
    options: &CheckOptions,
    mut initial: FileCheckResult,
) -> FileCheckResult {
    // Keep the original diagnostics and Python text for rollback, without copying cell outputs.
    let original_code = notebook.source_code().to_owned();
    let mut latest = None;
    for _ in 0..MAX_FIX_ITERATIONS {
        let current = latest.as_ref().unwrap_or(&initial);
        let pass = apply_fixes_with_edits(
            notebook.source_code(),
            &current.diagnostics,
            options.unsafe_fixes,
            current.import_from_ranges.as_deref(),
        );
        if pass.applied == 0 || pass.source == notebook.source_code() {
            break;
        }
        if let Some(failure) = oversized_source(&pass.source, path) {
            return failure;
        }
        notebook.update(&source_map(&pass.edits), pass.source);
        if notebook.source_code() == original_code {
            return initial;
        }
        let mut next = check_cells(notebook, path, rules, &options.config, Some(options));
        if let Some(error) = next.syntax_error {
            rollback(&mut initial, notebook, error);
            initial.source = Some(original_code);
            return initial;
        }
        next.fixes_applied = current.fixes_applied + pass.applied;
        next.max_fixed_severity = current.max_fixed_severity;
        if let Some(previous) = latest {
            next.fix_counts = previous.fix_counts;
        }
        record_applied_fixes(
            &mut next.fix_counts,
            &mut next.max_fixed_severity,
            &pass.records,
        );
        latest = Some(next);
    }
    let Some(mut result) = latest else {
        return initial;
    };
    let mut bytes = Vec::new();
    if let Err(err) = notebook.write(&mut bytes) {
        return io_failure(path, err.to_string());
    }
    let fixed = match String::from_utf8(bytes) {
        Ok(fixed) => fixed,
        Err(err) => return io_failure(path, err.to_string()),
    };
    result.diff = Some(FileDiff {
        path: path.to_path_buf(),
        original: source.to_owned(),
        fixed,
    });
    result
}

/// Check notebook JSON. Diagnostic offsets refer to concatenated Python, while diffs always
/// contain notebook JSON so stdin and disk previews describe the exact bytes that would be written.
pub(crate) fn check_notebook_source(
    source: &str,
    path: &Path,
    rule_set: &RuleSet,
    config: &Config,
    options: Option<&CheckOptions>,
) -> FileCheckResult {
    if let Some(failure) = oversized_source(source, path) {
        return failure;
    }
    let (mut notebook, cell_ids) = match parse_notebook(source) {
        Ok(parsed) => parsed,
        Err(err) => return io_failure(path, err.to_string()),
    };
    if !notebook.is_python_notebook() || notebook.index().iter().next().is_none() {
        return FileCheckResult::default();
    }
    let rules = rule_set.without_selectors(IMPORTABLE_MODULE_RULES);
    let mut result = check_cells(&notebook, path, &rules, config, options);
    if let Some(options) = options
        && (options.fix || options.fix_output == FixOutput::Diff)
        && result
            .diagnostics
            .iter()
            .any(|d| is_fix_eligible(d, options.unsafe_fixes))
    {
        result = fix_notebook(&mut notebook, source, path, &rules, options, result);
    }
    if options.is_some_and(|o| !o.capture_sources || result.diagnostics.is_empty()) {
        result.source = None;
    } else if result.syntax_error.is_none() && result.source.is_none() {
        result.source = Some(notebook.source_code().to_owned());
    }
    if result.syntax_error.is_none()
        && result.diagnostics.is_empty()
        && result.fix_warnings.is_empty()
    {
        result.notebook = None;
    } else if let Some(map) = &mut result.notebook {
        map.cell_ids = cell_ids;
    }
    result
}

pub(crate) fn check_notebook_with_options(
    source: &str,
    path: &Path,
    options: &CheckOptions,
) -> FileCheckResult {
    let rules = options.config.rule_set_for_path(&options.rule_set, path);
    check_notebook_source(source, path, &rules, &options.config, Some(options))
}
