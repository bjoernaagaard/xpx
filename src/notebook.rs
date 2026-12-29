//! Jupyter notebook (`.ipynb`) analysis built on `ruff_notebook`.
//!
//! All Python code cells are checked as one module, so imports in an early cell activate packs and
//! resolve aliases in later cells. Diagnostics keep offsets into that concatenated source, and
//! [`NotebookMap`] translates them to cell coordinates when they are rendered.

use std::fmt;
use std::path::{Path, PathBuf};

use ruff_diagnostics::IsolationLevel;
use ruff_notebook::{Cell, CellOffsets, Notebook, NotebookError, NotebookIndex, RawNotebook};
use ruff_python_ast::AnyNodeRef;
use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
use ruff_python_parser::{Mode, ParseOptions, parse_cells_unchecked};
use ruff_source_file::{LineColumn, LineIndex, OneIndexed, UniversalNewlineIterator};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

use crate::Session;
use crate::checker::ModuleInput;
use crate::diagnostic::{Diagnostic, IMPORT_ALIAS_ISOLATION_GROUP, apply_fixes_with_edits};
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

pub(crate) fn has_notebook_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
}

/// Returns `true` if `path`, or the file it links to, has an `.ipynb` extension in any case.
pub(crate) fn is_notebook_path(path: &Path) -> bool {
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
    pub(crate) fn new(notebook: &Notebook) -> Self {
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
    pub(crate) fn clamp_to_cell(&self, range: TextRange) -> TextRange {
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
    let cell_ids = stored_cell_ids(&raw.cells);
    let notebook = Notebook::from_raw_notebook(raw, source.ends_with('\n'))?;
    Ok((notebook, cell_ids))
}

fn stored_cell_ids(cells: &[Cell]) -> Vec<Option<String>> {
    cells
        .iter()
        .map(|cell| match cell {
            Cell::Code(cell) => cell.id.clone(),
            Cell::Markdown(cell) => cell.id.clone(),
            Cell::Raw(cell) => cell.id.clone(),
        })
        .collect()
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

/// Escape bodies are opaque to alias resolution, including in assignments like `out = !cmd`.
#[derive(Default)]
struct EscapeCommands {
    found: bool,
}

impl SourceOrderVisitor<'_> for EscapeCommands {
    fn enter_node(&mut self, node: AnyNodeRef<'_>) -> TraversalSignal {
        self.found |= matches!(
            node,
            AnyNodeRef::StmtIpyEscapeCommand(_) | AnyNodeRef::ExprIpyEscapeCommand(_)
        );
        if self.found {
            TraversalSignal::Skip
        } else {
            TraversalSignal::Traverse
        }
    }
}

fn renames_import(diagnostic: &Diagnostic) -> bool {
    // Redundant re-exports (`import os as os`) keep the binding and are not isolated.
    (diagnostic.rule.id == crate::rules::python::import_alias::RULE.id
        || diagnostic.rule.id == crate::rules::numpy::numpy_import_alias::RULE.id)
        && diagnostic.fix.as_ref().is_some_and(|fix| {
            fix.isolation() == IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP)
        })
}

/// Keep fixes atomic. An alias rename or import insertion may affect another cell even
/// when no individual edit spans the synthetic separator.
fn rejected_fix_reason(
    diagnostic: &Diagnostic,
    map: &NotebookMap,
    code: &str,
    has_escapes: bool,
) -> Option<&'static str> {
    let fix = diagnostic.fix.as_ref()?;
    let Some(cell) = map.cell_range(diagnostic.range.start()).filter(|range| {
        range.contains_range(diagnostic.range)
            && fix
                .edits()
                .iter()
                .all(|edit| range.contains_range(edit.range()))
    }) else {
        return Some("skipped autofix outside a single code cell");
    };
    if has_escapes && renames_import(diagnostic) {
        return Some(
            "skipped import rename because IPython escape commands may reference the alias",
        );
    }
    // IPython requires a cell magic to lead the cell, even though its parser accepts
    // an import inserted before it. Protect the header and any preceding blank lines.
    let first = UniversalNewlineIterator::with_offset(&code[cell], cell.start())
        .find(|line| !line.as_str().trim().is_empty())?;
    (first.as_str().trim_start().starts_with("%%")
        && fix.edits().iter().any(|edit| edit.start() <= first.end()))
    .then_some("skipped autofix that would change or displace a leading cell magic")
}

fn restrict_to_cell(
    result: &mut FileCheckResult,
    map: &NotebookMap,
    code: &str,
    fixing: Option<bool>,
    has_escapes: bool,
) {
    for diagnostic in &mut result.diagnostics {
        if let Some(reason) = rejected_fix_reason(diagnostic, map, code, has_escapes) {
            if fixing.is_some_and(|unsafe_fixes| is_fix_eligible(diagnostic, unsafe_fixes)) {
                result.fix_warnings.push(FixWarning {
                    path: diagnostic.path.clone(),
                    rule: Some(diagnostic.rule.id),
                    line: Some(diagnostic.location.line.get()),
                    message: reason.to_string(),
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
    session: &Session<'_>,
    options: Option<&CheckOptions>,
) -> FileCheckResult {
    let code = notebook.source_code();
    let map = NotebookMap::new(notebook);
    let check = |input: ModuleInput<'_>| {
        let module = input.module;
        let mut result = check_parsed_with_resolved_rules(input, code, path, rules, session.config);
        if let Some(options) = options {
            result = filter_min_severity(result, options.min_severity);
        }
        let fixing = options.filter(|o| o.fix || o.fix_output == FixOutput::Diff);
        let mut escapes = EscapeCommands::default();
        if result.diagnostics.iter().any(renames_import) {
            escapes.visit_body(&module.body);
        }
        restrict_to_cell(
            &mut result,
            &map,
            code,
            fixing.map(|o| o.unsafe_fixes),
            escapes.found,
        );
        result
    };
    #[cfg(feature = "typed")]
    let activation = session
        .engine
        .active(code, Some(notebook), rules, path, session.config);
    #[cfg(feature = "typed")]
    if let Some(project_packs) = activation.typed {
        let mut result =
            session
                .engine
                .check(code, Some(notebook), path, session.config, |mut input| {
                    input.project_packs = project_packs;
                    check(input)
                });
        result.used_types = true;
        result.notebook = Some(map);
        return result;
    }
    #[cfg(test)]
    crate::count_parse();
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

    let mut result = check(ModuleInput {
        module: parsed.syntax(),
        project_packs: crate::registry::PackSet::default(),
        tokens: parsed.tokens(),
        #[cfg(feature = "typed")]
        typed: None,
    });
    #[cfg(feature = "typed")]
    {
        result.checked_imports = activation.checked_imports;
    }
    result.notebook = Some(map);
    result
}

/// Report a rejected pass against the original cell, even if earlier passes shifted its rows.
fn rollback(
    initial: &mut FileCheckResult,
    notebook: &Notebook,
    error: SyntaxDiagnostic,
    unsafe_fixes: bool,
) {
    let cell = notebook.index().cell(error.location.line);
    let Some(map) = initial.notebook.as_ref() else {
        return;
    };
    // Do not suggest a rejected edit again in the residual diagnostic or JSON.
    let mut candidates = initial
        .diagnostics
        .iter_mut()
        .filter(|d| is_fix_eligible(d, unsafe_fixes) && map.index.cell(d.location.line) == cell);
    let mut only = candidates.next().map(|d| {
        d.fix = None;
        (d.rule.id, d.location.line)
    });
    for other in candidates {
        other.fix = None;
        only = None;
    }
    let (rule, line) = if let Some((rule, line)) = only {
        (Some(rule), Some(line))
    } else {
        let start = map
            .index
            .iter()
            .find(|start| Some(start.cell_index()) == cell)
            .map(|start| start.start_row());
        (None, start)
    };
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

/// Validate object keys before conversion to `Value` can discard an earlier entry.
/// Each object has its own set, and Serde decodes escapes before we compare names.
struct UniqueKeys;

impl<'de> DeserializeSeed<'de> for UniqueKeys {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for UniqueKeys {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON with unique object keys")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut keys = FxHashSet::default();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate notebook object key"));
            }
            map.next_value_seed(UniqueKeys)?;
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(UniqueKeys)?.is_some() {}
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
}

/// With arbitrary precision, `serde_json` interprets an object beginning with this key
/// as a number, including when parsing both sides of the comparison. Reject that
/// ambiguity in the original input. Let `serde_json` decode any escaped key characters.
fn has_number_key_collision(source: &str) -> bool {
    source
        .split('{')
        .skip(1)
        .map(str::trim_start)
        .any(|object| {
            if !object.starts_with("\"$") && !object.starts_with("\"\\u0024") {
                return false;
            }
            let mut keys = serde_json::Deserializer::from_str(object).into_iter::<String>();
            matches!(keys.next(), Some(Ok(key)) if key == "$serde_json::private::Number")
        })
}

/// Ruff's typed schema can discard unknown metadata (e.g. siblings of vscode.languageId).
/// Compare the JSON values before accepting a write, allowing only code source changes and
/// Ruff's synthesis of missing cell IDs in nbformat 4.5+.
fn preserves_notebook_data(source: &str, fixed: &str) -> bool {
    if UniqueKeys
        .deserialize(&mut serde_json::Deserializer::from_str(source))
        .is_err()
    {
        return false;
    }
    let (Ok(mut before), Ok(mut after)) = (
        serde_json::from_str::<Value>(source),
        serde_json::from_str::<Value>(fixed),
    ) else {
        return false;
    };
    let generates_ids = before["nbformat_minor"]
        .as_i64()
        .is_some_and(|minor| minor >= 5);
    let (Some(original), Some(updated)) = (
        before.get_mut("cells").and_then(Value::as_array_mut),
        after.get_mut("cells").and_then(Value::as_array_mut),
    ) else {
        return false;
    };
    for (old, new) in original.iter_mut().zip(updated) {
        let (Some(old), Some(new)) = (old.as_object_mut(), new.as_object_mut()) else {
            return false;
        };
        if old.get("cell_type").and_then(Value::as_str) == Some("code") {
            old.remove("source");
            new.remove("source");
        }
        if generates_ids && !old.contains_key("id") && new.get("id").is_some_and(Value::is_string) {
            new.remove("id");
        }
    }
    // With serde_json's arbitrary_precision, decimal equality compares the original
    // digits instead of comparing two values rounded to the same f64.
    before == after && supported_numbers(&before) && !has_number_key_collision(source)
}

/// Limit integers to the signed/unsigned ranges supported by ordinary JSON readers.
fn supported_numbers(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.is_i64() || n.is_u64() || n.is_f64(),
        Value::Array(values) => values.iter().all(supported_numbers),
        Value::Object(fields) => fields.values().all(supported_numbers),
        _ => true,
    }
}

fn fix_notebook(
    notebook: &mut Notebook,
    source: &str,
    path: &Path,
    (rules, options): (&RuleSet, &CheckOptions),
    edits: &mut Session<'_>,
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
        let map = source_map(&pass.edits);
        #[cfg(feature = "typed")]
        if let Err(err) = edits.engine.update(&pass.source, &map) {
            return io_failure(path, err.message);
        }
        notebook.update(&map, pass.source);
        if notebook.source_code() == original_code {
            return initial;
        }
        let mut next = check_cells(notebook, path, rules, edits, Some(options));
        if next.io_error.is_some() {
            return next;
        }
        if let Some(error) = next.syntax_error {
            rollback(&mut initial, notebook, error, options.unsafe_fixes);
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
    if !preserves_notebook_data(source, &fixed) {
        for diagnostic in &mut initial.diagnostics {
            if is_fix_eligible(diagnostic, options.unsafe_fixes) {
                diagnostic.fix = None;
            }
        }
        initial.fix_warnings.push(FixWarning {
            path: path.to_path_buf(),
            rule: None,
            line: None,
            message: "skipped notebook autofixes because metadata, outputs, or other notebook data could not be preserved safely".to_string(),
        });
        initial.source = Some(original_code);
        return initial;
    }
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
    session: &Session<'_>,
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
    let mut result = check_cells(&notebook, path, &rules, session, options);
    if let Some(options) = options
        && (options.fix || options.fix_output == FixOutput::Diff)
        && result
            .diagnostics
            .iter()
            .any(|d| is_fix_eligible(d, options.unsafe_fixes))
    {
        result = fix_notebook(
            &mut notebook,
            source,
            path,
            (&rules, options),
            &mut session.for_edits(),
            result,
        );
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
        map.cell_ids = if result.diff.is_some() {
            stored_cell_ids(notebook.cells())
        } else {
            cell_ids
        };
    }
    result
}

pub(crate) fn check_notebook_with_options(
    source: &str,
    path: &Path,
    options: &CheckOptions,
    session: &Session<'_>,
) -> FileCheckResult {
    let rules = options.config.rule_set_for_path(&options.rule_set, path);
    check_notebook_source(source, path, &rules, session, Some(options))
}
