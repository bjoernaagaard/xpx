//! Read-only Jupyter notebook (`.ipynb`) analysis built on `ruff_notebook`.
//!
//! All Python code cells are checked as one module, so imports in an early cell activate packs and
//! resolve aliases in later cells. Diagnostics keep offsets into that concatenated source, and
//! [`NotebookMap`] translates them to cell coordinates when they are rendered.

use std::fmt;
use std::path::{Path, PathBuf};

use ruff_notebook::{Cell, CellOffsets, Notebook, NotebookError, NotebookIndex, RawNotebook};
use ruff_python_ast::PySourceType;
use ruff_python_parser::{ParseOptions, parse_cells_unchecked};
use ruff_source_file::{LineColumn, LineIndex, OneIndexed};
use ruff_text_size::{TextRange, TextSize};
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::config::Config;
use crate::diagnostic::Diagnostic;
use crate::registry::RuleSet;
use crate::suppression::UNUSED_SUPPRESSION_RULE;
use crate::{
    CheckOptions, FileCheckResult, FixOutput, SyntaxDiagnostic, filter_min_severity, io_failure,
    oversized_source,
};

/// Notebook coordinate maps for every checked notebook with something to report.
pub type NotebookMaps = FxHashMap<PathBuf, NotebookMap>;

const FIX_UNSUPPORTED: &str = "autofix is not supported for Jupyter notebooks (.ipynb), which are \
    analyzed read-only; run without `--fix`/`--diff`, or skip notebooks in directory scans with \
    `extend-exclude = [\"*.ipynb\"]`";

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
    fn new(notebook: &Notebook, cell_ids: Vec<Option<String>>) -> Self {
        Self {
            index: notebook.index().clone(),
            cell_offsets: notebook.cell_offsets().clone(),
            cell_ids,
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

/// Check notebook JSON without fixes. Notebooks for other languages and notebooks without Python
/// cells produce an empty result.
///
/// The returned `source` is the concatenated Python source that diagnostic ranges refer to.
pub(crate) fn check_notebook_source(
    source: &str,
    path: &Path,
    rule_set: &RuleSet,
    config: &Config,
) -> FileCheckResult {
    if let Some(failure) = oversized_source(source, path) {
        return failure;
    }
    let (notebook, cell_ids) = match parse_notebook(source) {
        Ok(parsed) => parsed,
        Err(err) => return io_failure(path, err.to_string()),
    };
    if !notebook.is_python_notebook() || notebook.index().iter().next().is_none() {
        return FileCheckResult::default();
    }

    let code = notebook.source_code();
    let map = NotebookMap::new(&notebook, cell_ids);
    let parsed = parse_cells_unchecked(
        code,
        notebook.cell_offsets().content_ranges(),
        &ParseOptions::from(PySourceType::Ipynb),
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

    let rule_set = &rule_set.without_selectors(IMPORTABLE_MODULE_RULES);
    let mut diagnostics = Checker::check_module_with_config(
        parsed.syntax(),
        parsed.tokens(),
        code,
        path,
        rule_set,
        config,
    );
    for diagnostic in &mut diagnostics {
        diagnostic.fix = None;
        diagnostic.range = map.clamp_to_cell(diagnostic.range);
        use_cell_line_in_message(diagnostic, &map);
    }

    FileCheckResult {
        diagnostics,
        source: Some(code.to_string()),
        notebook: Some(map),
        ..FileCheckResult::default()
    }
}

/// Check a notebook under `options`, refusing `--fix` and `--diff` before any analysis.
pub(crate) fn check_notebook_with_options(
    source: &str,
    path: &Path,
    options: &CheckOptions,
) -> FileCheckResult {
    if options.fix || options.fix_output == FixOutput::Diff {
        return io_failure(path, FIX_UNSUPPORTED.to_string());
    }
    let effective_rules = options.config.rule_set_for_path(&options.rule_set, path);
    let mut result = filter_min_severity(
        check_notebook_source(source, path, effective_rules.as_ref(), &options.config),
        options.min_severity,
    );
    if !options.capture_sources || result.diagnostics.is_empty() {
        result.source = None;
    }
    if result.syntax_error.is_none() && result.diagnostics.is_empty() {
        result.notebook = None;
    }
    result
}
