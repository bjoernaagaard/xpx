use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::path::PathBuf;

use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet, renderer::DecorStyle};
use ruff_diagnostics::{Applicability, Edit, Fix, IsolationLevel};
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_python_parser::{parse_expression, parse_module};
use ruff_source_file::{LineColumn, LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::registry::{RuleMeta, Severity};
use crate::{CheckSummary, FileIoError, FixWarning, SyntaxDiagnostic};

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub rule: &'static RuleMeta,
    pub severity: Severity,
    pub path: PathBuf,
    pub range: TextRange,
    pub location: LineColumn,
    pub message: String,
    pub fix: Option<Fix>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    Pretty,
    #[value(alias = "compact")]
    Concise,
    Json,
}

#[derive(Debug, Serialize)]
struct JsonItem<'a> {
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pack: Option<&'a str>,
    severity: Severity,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<u32>,
    message: &'a str,
    fixable: bool,
}

pub fn format_diagnostics(summary: &CheckSummary, format: OutputFormat, styled: bool) -> String {
    match format {
        OutputFormat::Pretty => format_pretty(&summary.diagnostics, &summary.sources, styled),
        OutputFormat::Concise => format_concise(&summary.diagnostics),
        OutputFormat::Json => format_json(
            &summary.diagnostics,
            &summary.syntax_errors,
            &summary.io_errors,
            &summary.fix_warnings,
        ),
    }
}

fn format_concise(diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        let _ = writeln!(
            out,
            "{}:{}:{}: [{}] {}",
            diag.path.display(),
            diag.location.line.get(),
            diag.location.column.get(),
            diag.rule.id,
            diag.message,
        );
    }
    out
}

fn format_json(
    diagnostics: &[Diagnostic],
    syntax_errors: &[SyntaxDiagnostic],
    io_errors: &[FileIoError],
    fix_warnings: &[FixWarning],
) -> String {
    let mut items: Vec<JsonItem<'_>> = Vec::with_capacity(
        diagnostics.len() + syntax_errors.len() + io_errors.len() + fix_warnings.len(),
    );

    for err in io_errors {
        items.push(JsonItem {
            kind: "io-error",
            rule: None,
            pack: None,
            severity: Severity::Error,
            path: err.path.display().to_string(),
            line: None,
            column: None,
            start: None,
            end: None,
            message: &err.message,
            fixable: false,
        });
    }

    for err in syntax_errors {
        items.push(JsonItem {
            kind: "syntax-error",
            rule: None,
            pack: None,
            severity: Severity::Error,
            path: err.path.display().to_string(),
            line: Some(err.location.line.get()),
            column: Some(err.location.column.get()),
            start: None,
            end: None,
            message: &err.message,
            fixable: false,
        });
    }

    for warning in fix_warnings {
        items.push(JsonItem {
            kind: "fix-warning",
            rule: warning.rule,
            pack: warning
                .rule
                .and_then(|id| id.split_once('/').map(|(p, _)| p)),
            severity: Severity::Warning,
            path: warning.path.display().to_string(),
            line: warning.line,
            column: None,
            start: None,
            end: None,
            message: &warning.message,
            fixable: false,
        });
    }

    for d in diagnostics {
        items.push(JsonItem {
            kind: "diagnostic",
            rule: Some(d.rule.id),
            pack: Some(d.rule.pack.as_str()),
            severity: d.severity,
            path: d.path.display().to_string(),
            line: Some(d.location.line.get()),
            column: Some(d.location.column.get()),
            start: Some(d.range.start().to_u32()),
            end: Some(d.range.end().to_u32()),
            message: &d.message,
            fixable: d.fix.is_some(),
        });
    }

    let mut json = serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string());
    json.push('\n');
    json
}

fn format_pretty<S: BuildHasher>(
    diagnostics: &[Diagnostic],
    sources: &HashMap<PathBuf, String, S>,
    styled: bool,
) -> String {
    let renderer = if styled {
        Renderer::styled().decor_style(DecorStyle::Unicode)
    } else {
        Renderer::plain().decor_style(DecorStyle::Unicode)
    };
    let mut line_indices: FxHashMap<&PathBuf, LineIndex> = FxHashMap::default();
    let mut out = String::new();

    for diag in diagnostics {
        let level = match diag.severity {
            Severity::Error => Level::ERROR,
            Severity::Warning => Level::WARNING,
            Severity::Info => Level::INFO,
            Severity::Hint => Level::HELP,
        };
        let title = format!("[{}] {}", diag.rule.id, diag.message);
        let start = diag.range.start().to_usize();
        let end = diag.range.end().to_usize();

        if let Some(source) = sources.get(&diag.path)
            && start <= end
            && end <= source.len()
            && source.is_char_boundary(start)
            && source.is_char_boundary(end)
        {
            let index = line_indices
                .entry(&diag.path)
                .or_insert_with(|| LineIndex::from_source_text(source));
            let line_count = index.line_count();
            let start_line = index.line_index(diag.range.start()).get();
            let end_line = index.line_index(diag.range.end()).get();
            let win_start_line = start_line.saturating_sub(2).max(1);
            let win_end_line = (end_line + 2).min(line_count);
            let win_start = index
                .line_start(
                    OneIndexed::new(win_start_line).unwrap_or(OneIndexed::MIN),
                    source,
                )
                .to_usize();
            let win_end = index
                .line_end(
                    OneIndexed::new(win_end_line).unwrap_or(OneIndexed::MIN),
                    source,
                )
                .to_usize();

            if win_start <= start && end <= win_end && win_end <= source.len() {
                let window = &source[win_start..win_end];
                let rel_start = start - win_start;
                let rel_end = end - win_start;
                let path_str = diag.path.display().to_string();
                let report = &[level.primary_title(title).element(
                    Snippet::source(window)
                        .line_start(win_start_line)
                        .path(&path_str)
                        .annotation(AnnotationKind::Primary.span(rel_start..rel_end)),
                )];
                let _ = writeln!(out, "{}", renderer.render(report));
                continue;
            }
        }

        let _ = writeln!(
            out,
            "{}:{}:{}: {}",
            diag.path.display(),
            diag.location.line.get(),
            diag.location.column.get(),
            title,
        );
    }

    out
}

fn edits_conflict(a: &Edit, b: &Edit) -> bool {
    if a.range().is_empty() && b.range().is_empty() {
        return a.start() == b.start();
    }
    if a.range().is_empty() {
        return a.start() >= b.start() && a.start() < b.end();
    }
    if b.range().is_empty() {
        return b.start() >= a.start() && b.start() < a.end();
    }
    a.start() < b.end() && b.start() < a.end()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditCheck {
    Ok,
    Duplicate,
    Conflict,
}

fn is_python_identifier(s: &str) -> bool {
    !s.is_empty()
        && parse_expression(s).is_ok_and(|parsed| {
            matches!(parsed.expr(), Expr::Name(_))
                && parsed.expr().range().len().to_usize() == s.len()
        })
}

pub(crate) fn collect_import_from_ranges_from_body(body: &[Stmt]) -> Vec<TextRange> {
    struct ImportFromCollector {
        ranges: Vec<TextRange>,
    }
    impl<'a> StatementVisitor<'a> for ImportFromCollector {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if let Stmt::ImportFrom(imp) = stmt {
                self.ranges.push(imp.range());
            } else {
                walk_stmt(self, stmt);
            }
        }
    }
    let mut collector = ImportFromCollector { ranges: Vec::new() };
    collector.visit_body(body);
    collector.ranges
}

fn collect_import_from_ranges(source: &str) -> Vec<TextRange> {
    let Ok(parsed) = parse_module(source) else {
        return Vec::new();
    };
    collect_import_from_ranges_from_body(&parsed.syntax().body)
}

enum ImportFromRanges<'a> {
    Precomputed(&'a [TextRange]),
    Lazy(Option<Vec<TextRange>>),
}

impl ImportFromRanges<'_> {
    fn as_slice(&mut self, source: &str) -> &[TextRange] {
        match self {
            Self::Precomputed(ranges) => ranges,
            Self::Lazy(cached) => cached.get_or_insert_with(|| collect_import_from_ranges(source)),
        }
    }
}

/// Returns `true` only for zero-width import insertions that are safe to deduplicate across
/// distinct fixes: standalone `import`/`from ... import` statements or `Insertion::existing_import`
/// symbol additions inside a parsed `Stmt::ImportFrom`. Non-idempotent insertions such as closing
/// `)` never match.
fn is_idempotent_import_insertion(
    edit: &Edit,
    source: &str,
    import_from_ranges: &mut ImportFromRanges<'_>,
) -> bool {
    if !edit.range().is_empty() {
        return false;
    }
    let content = edit.content().unwrap_or("");
    if content.is_empty() {
        return false;
    }

    // Standalone import statement(s) emitted with a line boundary.
    if content.contains('\n')
        && let Ok(parsed) = parse_module(content.trim())
        && !parsed.suite().is_empty()
        && parsed
            .suite()
            .iter()
            .all(|stmt| matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_)))
    {
        return true;
    }

    // Existing `from <mod> import ...` extension (e.g. `, Foo`, `,\n    Foo`, or `\n    Foo,`).
    let trimmed = content.trim();
    let candidate_ident = trimmed
        .strip_prefix(',')
        .or_else(|| trimmed.strip_suffix(','))
        .map(str::trim);
    if let Some(ident) = candidate_ident
        && is_python_identifier(ident)
    {
        let ranges = import_from_ranges.as_slice(source);
        let offset = edit.start();
        if ranges
            .iter()
            .any(|range| range.start() < offset && offset <= range.end())
        {
            return true;
        }
    }

    false
}

/// Checks conflict/duplicate against a sorted list of non-overlapping accepted edits in O(log K).
fn check_against_sorted(
    sorted: &[Edit],
    candidate: &Edit,
    source: &str,
    import_from_ranges: &mut ImportFromRanges<'_>,
) -> EditCheck {
    let pos =
        sorted.partition_point(|e| (e.start(), e.end()) < (candidate.start(), candidate.end()));

    if candidate.range().is_empty() {
        let has_exact = sorted[pos..]
            .iter()
            .take_while(|e| (e.start(), e.end()) == (candidate.start(), candidate.end()))
            .any(|e| e == candidate);
        if has_exact && is_idempotent_import_insertion(candidate, source, import_from_ranges) {
            return EditCheck::Duplicate;
        }
    }

    if let Some(prev) = pos.checked_sub(1).and_then(|i| sorted.get(i))
        && edits_conflict(candidate, prev)
    {
        return EditCheck::Conflict;
    }
    for next in &sorted[pos..] {
        if edits_conflict(candidate, next) {
            return EditCheck::Conflict;
        }
        if next.start() > candidate.end() {
            break;
        }
    }
    EditCheck::Ok
}

fn intra_fix_edits_overlap(a: &Edit, b: &Edit) -> bool {
    if a.range().is_empty() && b.range().is_empty() {
        return false;
    }
    if a.range().is_empty() {
        return b.start() < a.start() && a.start() < b.end();
    }
    if b.range().is_empty() {
        return a.start() < b.start() && b.start() < a.end();
    }
    a.start() < b.end() && b.start() < a.end()
}

/// Isolation group shared by import-aliasing rewrites and fixes that reference an existing
/// non-canonical import alias, preventing both from applying in the same pass.
pub(crate) const IMPORT_ALIAS_ISOLATION_GROUP: u32 = 0x494D_5041;

pub(crate) struct AppliedPass {
    pub source: String,
    pub applied: usize,
    pub edits: Vec<Edit>,
    pub keys: Vec<(&'static str, TextRange)>,
}

/// Apply one conflict-free pass of eligible fixes in O(N) forward order, respecting
/// [`Fix::isolation`] and deduplicating identical idempotent import insertions.
#[must_use]
pub fn apply_fixes(
    source: &str,
    diagnostics: &[Diagnostic],
    include_unsafe: bool,
) -> (String, usize) {
    let pass = apply_fixes_iter(source, diagnostics.iter(), include_unsafe, None);
    (pass.source, pass.applied)
}

pub(crate) fn apply_fixes_with_edits(
    source: &str,
    diagnostics: &[Diagnostic],
    include_unsafe: bool,
    import_from_ranges: Option<&[TextRange]>,
) -> AppliedPass {
    apply_fixes_iter(
        source,
        diagnostics.iter(),
        include_unsafe,
        import_from_ranges,
    )
}

pub(crate) fn apply_fixes_refs_with_edits(
    source: &str,
    diagnostics: &[&Diagnostic],
    include_unsafe: bool,
    import_from_ranges: Option<&[TextRange]>,
) -> AppliedPass {
    apply_fixes_iter(
        source,
        diagnostics.iter().copied(),
        include_unsafe,
        import_from_ranges,
    )
}

fn apply_fixes_iter<'a>(
    source: &str,
    diagnostics: impl IntoIterator<Item = &'a Diagnostic>,
    include_unsafe: bool,
    precomputed_import_from_ranges: Option<&[TextRange]>,
) -> AppliedPass {
    // Maintained sorted by `(start, end)` and pairwise non-overlapping.
    let mut accepted_edits: Vec<Edit> = Vec::new();
    let mut seen_groups: FxHashSet<u32> = FxHashSet::default();
    let mut import_from_ranges = match precomputed_import_from_ranges {
        Some(ranges) => ImportFromRanges::Precomputed(ranges),
        None => ImportFromRanges::Lazy(None),
    };
    let mut applied_fixes = 0;
    let mut applied_keys: Vec<(&'static str, TextRange)> = Vec::new();

    for diag in diagnostics {
        let Some(fix) = &diag.fix else {
            continue;
        };
        let allowed = match fix.applicability() {
            Applicability::Safe => true,
            Applicability::Unsafe => include_unsafe,
            Applicability::DisplayOnly => false,
        };
        if !allowed {
            continue;
        }
        if let IsolationLevel::Group(group_id) = fix.isolation()
            && seen_groups.contains(&group_id)
        {
            continue;
        }

        let fix_edits = fix.edits();
        let mut to_insert: Vec<&Edit> = Vec::with_capacity(fix_edits.len());
        let mut has_conflict = false;
        for candidate in fix_edits {
            let start = candidate.start().to_usize();
            let end = candidate.end().to_usize();
            if end > source.len()
                || !source.is_char_boundary(start)
                || !source.is_char_boundary(end)
            {
                has_conflict = true;
                break;
            }
            match check_against_sorted(&accepted_edits, candidate, source, &mut import_from_ranges)
            {
                EditCheck::Conflict => {
                    has_conflict = true;
                    break;
                }
                EditCheck::Duplicate => {}
                EditCheck::Ok => {
                    if to_insert
                        .iter()
                        .any(|prev| intra_fix_edits_overlap(prev, candidate))
                    {
                        has_conflict = true;
                        break;
                    }
                    to_insert.push(candidate);
                }
            }
        }
        if has_conflict || to_insert.is_empty() {
            continue;
        }

        if let IsolationLevel::Group(group_id) = fix.isolation() {
            seen_groups.insert(group_id);
        }
        for edit in to_insert {
            let pos = accepted_edits
                .partition_point(|e| (e.start(), e.end()) <= (edit.start(), edit.end()));
            accepted_edits.insert(pos, edit.clone());
        }
        applied_fixes += 1;
        applied_keys.push((diag.rule.id, diag.range));
    }

    if accepted_edits.is_empty() {
        return AppliedPass {
            source: source.to_string(),
            applied: 0,
            edits: Vec::new(),
            keys: Vec::new(),
        };
    }

    let mut updated = String::with_capacity(source.len());
    let mut cursor = 0usize;
    let mut applied_edits = Vec::with_capacity(accepted_edits.len());
    for edit in accepted_edits {
        let start = edit.start().to_usize();
        let end = edit.end().to_usize();
        if start < cursor || end > source.len() {
            continue;
        }
        updated.push_str(&source[cursor..start]);
        updated.push_str(edit.content().unwrap_or(""));
        cursor = end;
        applied_edits.push(edit);
    }
    updated.push_str(&source[cursor..]);

    AppliedPass {
        source: updated,
        applied: applied_fixes,
        edits: applied_edits,
        keys: applied_keys,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ruff_source_file::{LineColumn, OneIndexed};
    use ruff_text_size::TextSize;

    use super::*;
    use crate::rules::arch::reindex_is_default::RULE;

    fn make_diag(fix: Fix) -> Diagnostic {
        Diagnostic {
            rule: &RULE,
            severity: RULE.severity,
            path: PathBuf::from("test.py"),
            range: TextRange::new(TextSize::from(0), TextSize::from(1)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::MIN,
            },
            message: String::new(),
            fix: Some(fix),
        }
    }

    #[test]
    fn same_offset_insertion_and_replacement_do_not_corrupt() {
        let src = "abcdef";
        let ins = Edit::insertion("X".to_string(), TextSize::from(2));
        let rep = Edit::range_replacement("Y".to_string(), TextRange::new(2.into(), 4.into()));
        let diags = vec![
            make_diag(Fix::safe_edit(ins)),
            make_diag(Fix::safe_edit(rep)),
        ];
        let (out, count) = apply_fixes(src, &diags, false);
        assert_eq!(count, 1);
        assert_eq!(out, "abXcdef");
    }

    #[test]
    fn deduplicates_identical_import_insertions_without_double_counting() {
        let src = "x = 1\ny = 2\n";
        let ins = Edit::insertion("import os\n".to_string(), TextSize::from(0));
        // Two fixes that consist solely of the same import insertion count as 1 applied fix.
        let diags = vec![
            make_diag(Fix::safe_edit(ins.clone())),
            make_diag(Fix::safe_edit(ins.clone())),
        ];
        let (out, count) = apply_fixes(src, &diags, false);
        assert_eq!(count, 1);
        assert_eq!(out, "import os\nx = 1\ny = 2\n");

        // Two fixes sharing the same import insertion plus distinct non-overlapping edits both apply.
        let f1 = Fix::safe_edits(
            ins.clone(),
            [Edit::range_replacement(
                "a".to_string(),
                TextRange::new(0.into(), 1.into()),
            )],
        );
        let f2 = Fix::safe_edits(
            ins,
            [Edit::range_replacement(
                "b".to_string(),
                TextRange::new(6.into(), 7.into()),
            )],
        );
        let (out_shared, count_shared) = apply_fixes(src, &[make_diag(f1), make_diag(f2)], false);
        assert_eq!(count_shared, 2);
        assert_eq!(out_shared, "import os\na = 1\nb = 2\n");

        // Isolation groups still allow only one fix per group per pass.
        let g1 = Fix::safe_edit(Edit::range_replacement(
            "a".to_string(),
            TextRange::new(0.into(), 1.into()),
        ))
        .isolate(IsolationLevel::Group(7));
        let g2 = Fix::safe_edit(Edit::range_replacement(
            "2".to_string(),
            TextRange::new(4.into(), 5.into()),
        ))
        .isolate(IsolationLevel::Group(7));
        let (out2, count2) = apply_fixes(src, &[make_diag(g1), make_diag(g2)], false);
        assert_eq!(count2, 1);
        assert_eq!(out2, "a = 1\ny = 2\n");
    }

    #[test]
    fn preserves_intra_fix_same_offset_insertion_order() {
        let src = "abcdef";
        let fix = Fix::safe_edits(
            Edit::insertion("A".to_string(), TextSize::from(2)),
            [
                Edit::insertion("B".to_string(), TextSize::from(2)),
                Edit::insertion("C".to_string(), TextSize::from(2)),
            ],
        );
        let (out, count) = apply_fixes(src, &[make_diag(fix)], false);
        assert_eq!(count, 1);
        assert_eq!(out, "abABCcdef");
    }

    #[test]
    fn does_not_deduplicate_non_idempotent_same_offset_insertions_across_fixes() {
        // Two nested wrapping fixes both inserting `)` at the exact same offset must conflict
        // rather than collapsing two required closing parens into one.
        let src = "f(g(x))";
        let f1 = Fix::safe_edits(
            Edit::insertion("wrap1(".to_string(), TextSize::from(0)),
            [Edit::insertion(")".to_string(), TextSize::from(7))],
        );
        let f2 = Fix::safe_edits(
            Edit::insertion("wrap2(".to_string(), TextSize::from(2)),
            [Edit::insertion(")".to_string(), TextSize::from(7))],
        );
        let (out, count) = apply_fixes(src, &[make_diag(f1), make_diag(f2)], false);
        assert_eq!(count, 1);
        assert_eq!(out, "wrap1(f(g(x)))");
    }

    #[test]
    fn deduplicates_import_insertions_with_multiple_same_offset_entries_and_existing_from() {
        // Fix 1 inserts two imports at offset 0; fix 2 shares the second import + edits line 1.
        let src = "x = 1\n";
        let imp_a = Edit::insertion("import a\n".to_string(), TextSize::from(0));
        let imp_b = Edit::insertion("import b\n".to_string(), TextSize::from(0));
        let f1 = Fix::safe_edits(imp_a, [imp_b.clone()]);
        let f2 = Fix::safe_edits(
            imp_b,
            [Edit::range_replacement(
                "2".to_string(),
                TextRange::new(4.into(), 5.into()),
            )],
        );
        let (out, count) = apply_fixes(src, &[make_diag(f1), make_diag(f2)], false);
        assert_eq!(count, 2);
        assert_eq!(out, "import a\nimport b\nx = 2\n");

        // Extending an existing `from ... import ...` deduplicates cleanly across fixes.
        let from_src = "from math import sin\na = 1\nb = 2\n";
        let ext = Edit::insertion(", cos".to_string(), TextSize::from(20));
        let e1 = Fix::safe_edits(
            ext.clone(),
            [Edit::range_replacement(
                "10".to_string(),
                TextRange::new(25.into(), 26.into()),
            )],
        );
        let e2 = Fix::safe_edits(
            ext,
            [Edit::range_replacement(
                "20".to_string(),
                TextRange::new(31.into(), 32.into()),
            )],
        );
        let diags = [make_diag(e1), make_diag(e2)];
        let (out_from, count_from) = apply_fixes(from_src, &diags, false);
        assert_eq!(count_from, 2);
        assert_eq!(out_from, "from math import sin, cos\na = 10\nb = 20\n");

        // Precomputed `Stmt::ImportFrom` ranges are authoritative without reparsing `source`.
        let with_ranges = apply_fixes_with_edits(
            from_src,
            &diags,
            false,
            Some(&[TextRange::new(0.into(), 20.into())]),
        );
        assert_eq!(with_ranges.applied, 2);
        assert_eq!(with_ranges.source, out_from);
        let without_ranges = apply_fixes_with_edits(from_src, &diags, false, Some(&[]));
        assert_eq!(without_ranges.applied, 1);

        // Multiline parenthesized `from ... import (...)` extensions also deduplicate cleanly.
        let multiline_from = "from math import (\n    sin,\n)\na = 1\nb = 2\n";
        let ml_offset =
            TextSize::try_from(multiline_from.find(")\n").expect("rparen")).expect("u32");
        let ml_ext = Edit::insertion("    cos,\n".to_string(), ml_offset);
        let a_pos = TextSize::try_from(multiline_from.find('1').expect("1")).expect("u32");
        let b_pos = TextSize::try_from(multiline_from.find('2').expect("2")).expect("u32");
        let m1 = Fix::safe_edits(
            ml_ext.clone(),
            [Edit::range_replacement(
                "10".to_string(),
                TextRange::new(a_pos, a_pos + TextSize::from(1)),
            )],
        );
        let m2 = Fix::safe_edits(
            ml_ext,
            [Edit::range_replacement(
                "20".to_string(),
                TextRange::new(b_pos, b_pos + TextSize::from(1)),
            )],
        );
        let (out_ml, count_ml) =
            apply_fixes(multiline_from, &[make_diag(m1), make_diag(m2)], false);
        assert_eq!(count_ml, 2);
        assert_eq!(
            out_ml,
            "from math import (\n    sin,\n    cos,\n)\na = 10\nb = 20\n"
        );

        // Semicolon-chained call after `from ... import ...` must NOT be treated as an import extension.
        let semi_src = "from math import sin; foo(a)\nx = 1\ny = 2\n";
        let semi_arg_pos = TextSize::try_from(semi_src.find(")\n").expect("rparen")).expect("u32");
        let semi_ins = Edit::insertion(", b".to_string(), semi_arg_pos);
        let sx1 = TextSize::try_from(semi_src.find('1').expect("1")).expect("u32");
        let sy2 = TextSize::try_from(semi_src.find('2').expect("2")).expect("u32");
        let s1 = Fix::safe_edits(
            semi_ins.clone(),
            [Edit::range_replacement(
                "10".to_string(),
                TextRange::new(sx1, sx1 + TextSize::from(1)),
            )],
        );
        let s2 = Fix::safe_edits(
            semi_ins,
            [Edit::range_replacement(
                "20".to_string(),
                TextRange::new(sy2, sy2 + TextSize::from(1)),
            )],
        );
        let (out_semi, count_semi) = apply_fixes(semi_src, &[make_diag(s1), make_diag(s2)], false);
        assert_eq!(count_semi, 1);
        assert_eq!(out_semi, "from math import sin; foo(a, b)\nx = 10\ny = 2\n");
    }

    #[test]
    fn json_format_includes_fix_warnings_and_stays_empty_array_when_clean() {
        let clean = CheckSummary::default();
        assert_eq!(
            format_diagnostics(&clean, OutputFormat::Json, false).trim(),
            "[]"
        );

        let mut summary = CheckSummary::default();
        summary.fix_warnings.push(FixWarning {
            path: PathBuf::from("broken.py"),
            rule: Some(RULE.id),
            line: Some(4),
            message: "skipped autofix (produced invalid Python: unexpected token)".to_string(),
        });
        let rendered = format_diagnostics(&summary, OutputFormat::Json, false);
        let parsed: serde_json::Value =
            serde_json::from_str(&rendered).expect("fix warnings must produce valid json");
        let items = parsed.as_array().expect("json output must remain an array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["kind"], "fix-warning");
        assert_eq!(items[0]["rule"], "arch/reindex-is-default");
        assert_eq!(items[0]["pack"], "arch");
        assert_eq!(items[0]["severity"], "warning");
        assert_eq!(items[0]["path"], "broken.py");
        assert_eq!(items[0]["line"], 4);
        assert_eq!(items[0]["fixable"], false);
    }
}
