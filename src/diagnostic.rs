use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::path::PathBuf;

use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet, renderer::DecorStyle};
use ruff_diagnostics::{Applicability, Edit, Fix, IsolationLevel};
use ruff_source_file::{LineColumn, LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::registry::{RuleMeta, Severity};
use crate::{FileIoError, SyntaxDiagnostic};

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

pub fn format_diagnostics<S: BuildHasher>(
    diagnostics: &[Diagnostic],
    syntax_errors: &[SyntaxDiagnostic],
    io_errors: &[FileIoError],
    sources: &HashMap<PathBuf, String, S>,
    format: OutputFormat,
    styled: bool,
) -> String {
    match format {
        OutputFormat::Pretty => format_pretty(diagnostics, sources, styled),
        OutputFormat::Concise => format_concise(diagnostics),
        OutputFormat::Json => format_json(diagnostics, syntax_errors, io_errors),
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
) -> String {
    let mut items: Vec<JsonItem<'_>> =
        Vec::with_capacity(diagnostics.len() + syntax_errors.len() + io_errors.len());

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

/// Checks conflict/duplicate against a sorted list of non-overlapping accepted edits in O(log K).
fn check_against_sorted(sorted: &[Edit], candidate: &Edit) -> (bool, bool) {
    let pos =
        sorted.partition_point(|e| (e.start(), e.end()) < (candidate.start(), candidate.end()));

    // Check immediate neighbors (and any equal-start entries) around `pos`.
    if let Some(prev) = pos.checked_sub(1).and_then(|i| sorted.get(i)) {
        if prev == candidate {
            return (false, true);
        }
        if edits_conflict(candidate, prev) {
            return (true, false);
        }
    }
    for next in &sorted[pos..] {
        if next == candidate {
            return (false, true);
        }
        if edits_conflict(candidate, next) {
            return (true, false);
        }
        if next.start() > candidate.end() {
            break;
        }
    }
    (false, false)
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

/// Apply one conflict-free pass of eligible fixes in O(N) forward order, respecting
/// [`Fix::isolation`] and deduplicating identical edits.
#[must_use]
pub fn apply_fixes(
    source: &str,
    diagnostics: &[Diagnostic],
    include_unsafe: bool,
) -> (String, usize) {
    // Maintained sorted by `(start, end)` and pairwise non-overlapping.
    let mut accepted_edits: Vec<Edit> = Vec::new();
    let mut seen_groups: FxHashSet<u32> = FxHashSet::default();
    let mut applied_fixes = 0;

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
            let (conflicts, duplicate) = check_against_sorted(&accepted_edits, candidate);
            if conflicts {
                has_conflict = true;
                break;
            }
            if !duplicate {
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
        if has_conflict {
            continue;
        }

        if let IsolationLevel::Group(group_id) = fix.isolation() {
            seen_groups.insert(group_id);
        }
        for edit in to_insert {
            let pos = accepted_edits
                .partition_point(|e| (e.start(), e.end()) < (edit.start(), edit.end()));
            accepted_edits.insert(pos, edit.clone());
        }
        applied_fixes += 1;
    }

    if accepted_edits.is_empty() {
        return (source.to_string(), 0);
    }

    let mut updated = String::with_capacity(source.len());
    let mut cursor = 0usize;
    for edit in accepted_edits {
        let start = edit.start().to_usize();
        let end = edit.end().to_usize();
        if start < cursor || end > source.len() {
            continue;
        }
        updated.push_str(&source[cursor..start]);
        updated.push_str(edit.content().unwrap_or(""));
        cursor = end;
    }
    updated.push_str(&source[cursor..]);

    (updated, applied_fixes)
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
    fn deduplicates_identical_insertions_and_respects_isolation_groups() {
        let src = "x = 1\n";
        let ins = Edit::insertion("import os\n".to_string(), TextSize::from(0));
        let diags = vec![
            make_diag(Fix::safe_edit(ins.clone())),
            make_diag(Fix::safe_edit(ins)),
        ];
        let (out, count) = apply_fixes(src, &diags, false);
        assert_eq!(count, 2);
        assert_eq!(out, "import os\nx = 1\n");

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
        assert_eq!(out2, "a = 1\n");
    }
}
