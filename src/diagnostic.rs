use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};

use annotate_snippets::{
    AnnotationKind, Group, Level, Origin, Patch, Renderer, Snippet, normalize_untrusted_str,
    renderer::DecorStyle,
};
use ruff_diagnostics::{Applicability, Edit, Fix, IsolationLevel};
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_python_parser::{parse_expression, parse_module};
use ruff_source_file::{LineColumn, LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::CheckSummary;
use crate::registry::{Pack, RuleMeta, Severity};

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub rule: &'static RuleMeta,
    pub severity: Severity,
    pub path: PathBuf,
    pub range: TextRange,
    pub location: LineColumn,
    pub message: String,
    pub fix: Option<Fix>,
    pub evidence: Vec<Evidence>,
}

/// Source provenance note attached to a byte range in the checked file.
#[derive(Debug, Clone)]
pub struct Evidence {
    pub range: TextRange,
    pub note: String,
}

impl Evidence {
    pub fn note(range: TextRange, note: &str) -> Self {
        Self {
            range,
            note: note.into(),
        }
    }
}

impl Diagnostic {
    pub fn new(
        rule: &'static RuleMeta,
        path: &Path,
        range: TextRange,
        location: LineColumn,
        message: impl Into<String>,
    ) -> Self {
        Self {
            rule,
            severity: rule.severity,
            path: path.to_path_buf(),
            range,
            location,
            message: message.into(),
            fix: None,
            evidence: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    Pretty,
    #[value(alias = "compact")]
    Concise,
    Json,
}

impl OutputFormat {
    /// Canonical lowercase CLI/config name for this output format.
    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pretty => "pretty",
            Self::Concise => "concise",
            Self::Json => "json",
        }
    }

    /// Returns `true` for machine-readable formats that include errors directly on stdout.
    #[inline]
    #[must_use]
    pub const fn is_structured(self) -> bool {
        matches!(self, Self::Json)
    }

    /// Returns `true` when rendering benefits from captured source buffers.
    #[inline]
    #[must_use]
    pub const fn needs_sources(self) -> bool {
        matches!(self, Self::Pretty | Self::Json)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnsafeFixesMode {
    /// Config unset and `--unsafe-fixes` not passed: apply/mark safe fixes and advertise remaining unsafe fixes.
    #[default]
    Hint,
    /// Config explicitly set `unsafe-fixes = false` and `--unsafe-fixes` not passed: safe fixes only, suppress unsafe hints.
    Disabled,
    /// CLI `--unsafe-fixes` (overrides `false`) or config `unsafe-fixes = true`: include unsafe fixes.
    Enabled,
}

impl UnsafeFixesMode {
    #[must_use]
    pub const fn resolve(cli_unsafe_fixes: bool, config_unsafe_fixes: Option<bool>) -> Self {
        if cli_unsafe_fixes {
            Self::Enabled
        } else {
            match config_unsafe_fixes {
                Some(true) => Self::Enabled,
                Some(false) => Self::Disabled,
                None => Self::Hint,
            }
        }
    }

    #[must_use]
    pub const fn applicability(self) -> Applicability {
        match self {
            Self::Enabled => Applicability::Unsafe,
            Self::Hint | Self::Disabled => Applicability::Safe,
        }
    }

    #[must_use]
    pub const fn includes_unsafe(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixDisplayMode {
    /// Read-only check mode: show `[*]` markers for eligible fixes and emit `--fix` / `--unsafe-fixes` hints.
    Check(UnsafeFixesMode),
    /// Fix application mode (`--fix`): suppress `[*]` markers and `--fix` hints, advertising remaining unsafe fixes only when `UnsafeFixesMode::Hint`.
    Fix(UnsafeFixesMode),
}

impl Default for FixDisplayMode {
    fn default() -> Self {
        Self::Check(UnsafeFixesMode::Hint)
    }
}

impl FixDisplayMode {
    /// Applicability threshold for displaying `[*]` markers (`None` during `--fix` runs).
    #[must_use]
    pub const fn marker_applicability(self) -> Option<Applicability> {
        match self {
            Self::Check(mode) => Some(mode.applicability()),
            Self::Fix(_) => None,
        }
    }
}

#[must_use]
pub fn is_fix_applicable(diag: &Diagnostic, required: Applicability) -> bool {
    diag.fix.as_ref().is_some_and(|fix| fix.applies(required))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatOptions {
    pub styled: bool,
    pub show_fixes: bool,
    pub fix_mode: FixDisplayMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleStatistic {
    pub rule: &'static str,
    pub pack: Pack,
    pub count: usize,
    pub fixable: usize,
    pub summary: &'static str,
}

#[must_use]
pub fn compute_statistics(diagnostics: &[Diagnostic]) -> Vec<RuleStatistic> {
    let mut counts: BTreeMap<&'static str, RuleStatistic> = BTreeMap::new();
    for diag in diagnostics {
        let entry = counts.entry(diag.rule.id).or_insert_with(|| RuleStatistic {
            rule: diag.rule.id,
            pack: diag.rule.pack,
            count: 0,
            fixable: 0,
            summary: diag.rule.summary,
        });
        entry.count += 1;
        if diag.fix.is_some() {
            entry.fixable += 1;
        }
    }
    let mut stats: Vec<RuleStatistic> = counts.into_values().collect();
    stats.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.rule.cmp(b.rule)));
    stats
}

#[must_use]
pub fn format_statistics(summary: &CheckSummary, format: OutputFormat) -> String {
    format_statistics_with_fix_mode(summary, format, FixDisplayMode::default())
}

#[must_use]
pub fn format_statistics_with_fix_mode(
    summary: &CheckSummary,
    format: OutputFormat,
    fix_mode: FixDisplayMode,
) -> String {
    match format {
        OutputFormat::Json => {
            let stats = compute_statistics(&summary.diagnostics);
            format_statistics_json(&stats)
        }
        OutputFormat::Pretty | OutputFormat::Concise => {
            format_statistics_text(&summary.diagnostics, fix_mode)
        }
    }
}

fn format_statistics_json(stats: &[RuleStatistic]) -> String {
    let mut json = serde_json::to_string_pretty(stats).unwrap_or_else(|_| "[]".to_string());
    json.push('\n');
    json
}

fn format_statistics_text(diagnostics: &[Diagnostic], fix_mode: FixDisplayMode) -> String {
    struct TextStatRow {
        rule: &'static str,
        count: usize,
        eligible: usize,
        summary: &'static str,
    }

    let marker_req = fix_mode.marker_applicability();
    let mut counts: BTreeMap<&'static str, TextStatRow> = BTreeMap::new();
    for diag in diagnostics {
        let entry = counts.entry(diag.rule.id).or_insert_with(|| TextStatRow {
            rule: diag.rule.id,
            count: 0,
            eligible: 0,
            summary: diag.rule.summary,
        });
        entry.count += 1;
        if marker_req.is_some_and(|req| is_fix_applicable(diag, req)) {
            entry.eligible += 1;
        }
    }

    let mut rows: Vec<TextStatRow> = counts.into_values().collect();
    rows.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.rule.cmp(b.rule)));
    let Some(first) = rows.first() else {
        return String::new();
    };
    let count_width = first.count.to_string().len();
    let rule_width = rows.iter().map(|r| r.rule.len()).max().unwrap_or(1);
    let show_markers = marker_req.is_some() && rows.iter().any(|r| r.eligible > 0);

    let mut out = String::new();
    for row in rows {
        if show_markers {
            let marker = if row.eligible == row.count {
                "[*]"
            } else if row.eligible > 0 {
                "[-]"
            } else {
                "[ ]"
            };
            let _ = writeln!(
                out,
                "{:>count_width$}  {:<rule_width$}  {marker}  {}",
                row.count, row.rule, row.summary,
            );
        } else {
            let _ = writeln!(
                out,
                "{:>count_width$}  {:<rule_width$}  {}",
                row.count, row.rule, row.summary,
            );
        }
    }
    out
}

const fn applicability_str(applicability: Applicability) -> &'static str {
    match applicability {
        Applicability::Safe => "safe",
        Applicability::Unsafe => "unsafe",
        Applicability::DisplayOnly => "display-only",
    }
}

#[derive(Debug, Serialize)]
struct JsonLocation {
    line: usize,
    column: usize,
}

impl From<LineColumn> for JsonLocation {
    fn from(loc: LineColumn) -> Self {
        Self {
            line: loc.line.get(),
            column: loc.column.get(),
        }
    }
}

#[derive(Debug, Serialize)]
struct JsonEdit<'a> {
    start: u32,
    end: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<JsonLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_location: Option<JsonLocation>,
    content: &'a str,
}

#[derive(Debug, Serialize)]
struct JsonFix<'a> {
    applicability: &'static str,
    edits: Vec<JsonEdit<'a>>,
}

#[derive(Debug, Serialize)]
struct JsonEvidence<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<JsonLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_location: Option<JsonLocation>,
    kind: &'static str,
    note: &'a str,
}

#[derive(Debug, Serialize)]
pub(crate) struct JsonItem<'a> {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<JsonFix<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<JsonEvidence<'a>>,
}

pub fn format_diagnostics(summary: &CheckSummary, format: OutputFormat, styled: bool) -> String {
    format_diagnostics_with_options(
        summary,
        format,
        FormatOptions {
            styled,
            show_fixes: false,
            fix_mode: FixDisplayMode::default(),
        },
    )
}

pub fn format_diagnostics_with_options(
    summary: &CheckSummary,
    format: OutputFormat,
    options: FormatOptions,
) -> String {
    match format {
        OutputFormat::Pretty => format_pretty(summary, options),
        OutputFormat::Concise => format_concise(summary, options),
        OutputFormat::Json => format_json(summary),
    }
}

#[must_use]
pub fn format_fix_hint(summary: &CheckSummary, fix_mode: FixDisplayMode) -> String {
    let (fixable, unsafe_mode) = match fix_mode {
        FixDisplayMode::Check(mode) => {
            let required = mode.applicability();
            let count = summary
                .diagnostics
                .iter()
                .filter(|d| is_fix_applicable(d, required))
                .count();
            (count, mode)
        }
        FixDisplayMode::Fix(mode) => (0, mode),
    };
    let hidden_unsafe = if unsafe_mode == UnsafeFixesMode::Hint {
        summary
            .diagnostics
            .iter()
            .filter(|d| {
                !is_fix_applicable(d, Applicability::Safe)
                    && is_fix_applicable(d, Applicability::Unsafe)
            })
            .count()
    } else {
        0
    };
    let unsafe_noun = if hidden_unsafe == 1 { "fix" } else { "fixes" };
    match (fixable, hidden_unsafe) {
        (0, 0) => String::new(),
        (f, 0) => format!("[*] {f} fixable with `--fix`.\n"),
        (0, u) => format!("{u} unsafe {unsafe_noun} available with `--fix --unsafe-fixes`.\n"),
        (f, u) => format!(
            "[*] {f} fixable with `--fix` ({u} unsafe {unsafe_noun} available with `--fix --unsafe-fixes`).\n"
        ),
    }
}

#[must_use]
pub fn format_fix_summary(summary: &CheckSummary) -> String {
    if summary.fixes_applied == 0 {
        return String::new();
    }
    let mut counts: Vec<(&'static str, usize)> = summary
        .fix_counts
        .iter()
        .map(|(&rule, &count)| (rule, count))
        .collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let mut out = String::new();
    let _ = writeln!(out, "Fixed {} issue(s):", summary.fixes_applied);
    if let Some(&(_, max_count)) = counts.first() {
        let count_width = max_count.to_string().len();
        for (rule, count) in counts {
            let _ = writeln!(out, "  {count:>count_width$}  {rule}");
        }
    }
    out
}

fn resolve_text_range<'a, S: BuildHasher>(
    path: &'a PathBuf,
    range: TextRange,
    sources: &HashMap<PathBuf, String, S>,
    line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
) -> Option<(LineColumn, LineColumn)> {
    let source = sources.get(path)?;
    let start = range.start().to_usize();
    let end = range.end().to_usize();
    if start > end
        || end > source.len()
        || !source.is_char_boundary(start)
        || !source.is_char_boundary(end)
    {
        return None;
    }
    let index = line_indices
        .entry(path)
        .or_insert_with(|| LineIndex::from_source_text(source));
    Some((
        index.line_column(range.start(), source),
        index.line_column(range.end(), source),
    ))
}

impl Evidence {
    fn json<'a>(
        &'a self,
        diag: &'a Diagnostic,
        summary: &'a CheckSummary,
        line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
    ) -> JsonEvidence<'a> {
        let resolved = resolve_text_range(&diag.path, self.range, &summary.sources, line_indices);
        let has_range = resolved.is_some() || !summary.sources.contains_key(&diag.path);
        JsonEvidence {
            start: has_range.then(|| self.range.start().to_u32()),
            end: has_range.then(|| self.range.end().to_u32()),
            location: resolved.map(|(start, _)| JsonLocation::from(start)),
            end_location: resolved.map(|(_, end)| JsonLocation::from(end)),
            kind: "note",
            note: &self.note,
        }
    }
}

fn format_concise(summary: &CheckSummary, options: FormatOptions) -> String {
    let marker_req = options.fix_mode.marker_applicability();
    let mut out = String::new();
    for diag in &summary.diagnostics {
        let fix_marker = if marker_req.is_some_and(|req| is_fix_applicable(diag, req)) {
            " [*]"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "{}:{}:{}: [{}]{fix_marker} {}",
            diag.path.display(),
            diag.location.line,
            diag.location.column,
            diag.rule.id,
            diag.message,
        );
    }
    out
}

fn build_json_fix<'a>(
    diag: &'a Diagnostic,
    fix: &'a Fix,
    summary: &'a CheckSummary,
    line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
) -> JsonFix<'a> {
    let edits = fix
        .edits()
        .iter()
        .map(|edit| {
            let (location, end_location) = match resolve_text_range(
                &diag.path,
                edit.range(),
                &summary.sources,
                line_indices,
            ) {
                Some((start_loc, end_loc)) => (
                    Some(JsonLocation::from(start_loc)),
                    Some(JsonLocation::from(end_loc)),
                ),
                None => (None, None),
            };
            JsonEdit {
                start: edit.start().to_u32(),
                end: edit.end().to_u32(),
                location,
                end_location,
                content: edit.content().unwrap_or(""),
            }
        })
        .collect();
    JsonFix {
        applicability: applicability_str(fix.applicability()),
        edits,
    }
}

pub(crate) fn json_items(summary: &CheckSummary) -> Vec<JsonItem<'_>> {
    let CheckSummary {
        diagnostics,
        syntax_errors,
        io_errors,
        fix_warnings,
        ..
    } = summary;
    let mut items: Vec<JsonItem<'_>> = Vec::with_capacity(
        diagnostics.len() + syntax_errors.len() + io_errors.len() + fix_warnings.len(),
    );
    let mut line_indices: FxHashMap<&PathBuf, LineIndex> = FxHashMap::default();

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
            fix: None,
            evidence: Vec::new(),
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
            fix: None,
            evidence: Vec::new(),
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
            fix: None,
            evidence: Vec::new(),
        });
    }

    for d in diagnostics {
        let fix = d
            .fix
            .as_ref()
            .map(|fix| build_json_fix(d, fix, summary, &mut line_indices));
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
            fix,
            evidence: d
                .evidence
                .iter()
                .map(|e| e.json(d, summary, &mut line_indices))
                .collect(),
        });
    }

    items
}

fn format_json(summary: &CheckSummary) -> String {
    let items = json_items(summary);
    let mut json = serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string());
    json.push('\n');
    json
}

fn build_patch_snippet<'a>(
    entries: &[(usize, usize, Cow<'a, str>)],
    source: &'a str,
    index: &LineIndex,
    first_line: usize,
) -> Option<Snippet<'a, Patch<'a>>> {
    let first_start = entries.first()?.0;
    let &(last_start, last_end, _) = entries.last()?;
    let line_count = index.line_count();
    let start_line = index
        .line_index(TextSize::try_from(first_start).ok()?)
        .get()
        .max(1);
    // When the final edit is non-empty and ends right after a line break, resolve `end_line`
    // from `last_end - 1` so `window` ends at `last_end` instead of pulling in the next line
    // (avoiding a `ruff_annotate_snippets` `replaced_highlights` out-of-bounds panic when a
    // trimmed patch collapses to an insertion at `last_end`).
    let end_byte = if last_start < last_end
        && source
            .get(..last_end)
            .is_some_and(|prefix| prefix.ends_with(['\n', '\r']))
    {
        last_end - 1
    } else {
        last_end
    };
    let end_line = index
        .line_index(TextSize::try_from(end_byte).ok()?)
        .get()
        .min(line_count);
    let win_start = index
        .line_start(
            OneIndexed::new(start_line).unwrap_or(OneIndexed::MIN),
            source,
        )
        .to_usize();
    let win_end = index
        .line_end(OneIndexed::new(end_line).unwrap_or(OneIndexed::MIN), source)
        .to_usize();
    if win_start > first_start || last_end > win_end || win_end > source.len() {
        return None;
    }

    let window = &source[win_start..win_end];
    let patches = entries.iter().map(|(start, end, content)| {
        Patch::new((start - win_start)..(end - win_start), content.clone())
    });
    Some(
        Snippet::source(window)
            .line_start(start_line.checked_sub(first_line)? + 1)
            .patches(patches),
    )
}

fn splits_crlf(source: &str, offset: usize) -> bool {
    let bytes = source.as_bytes();
    offset > 0 && bytes.get(offset) == Some(&b'\n') && bytes[offset - 1] == b'\r'
}

fn build_fix_suggestion_group<'a>(
    fix: &'a Fix,
    source: &'a str,
    index: &LineIndex,
    first_line: usize,
) -> Option<Group<'a>> {
    let edits = fix.edits();
    if edits.is_empty() {
        return None;
    }

    let mut coalesced: Vec<(usize, usize, Cow<'a, str>)> = Vec::with_capacity(edits.len());
    let mut has_full_line_deletion = false;
    for edit in edits {
        let mut start = edit.start().to_usize();
        let end = edit.end().to_usize();
        if start > end
            || end > source.len()
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
            || splits_crlf(source, start)
            || splits_crlf(source, end)
        {
            return None;
        }
        let mut content = edit.content().unwrap_or("");
        // Normalize full-line prefix-preserving replacements (`"a\n"` -> `"a\nb\n"`) into
        // insertions at `end`, avoiding `annotate_snippets` trim mismatches across line breaks.
        if start < end
            && let Some(orig) = source.get(start..end)
            && orig.ends_with('\n')
            && let Some(suffix) = content.strip_prefix(orig)
        {
            if suffix.is_empty() {
                continue;
            }
            start = end;
            content = suffix;
        }
        if start < end
            && content.is_empty()
            && source
                .get(start..end)
                .is_some_and(|orig| orig.ends_with('\n'))
        {
            has_full_line_deletion = true;
        }
        if let Some((_, prev_end, prev_content)) = coalesced.last_mut() {
            if start < *prev_end {
                return None;
            }
            // Merge adjacent/same-offset edits so `annotate_snippets` never sees touching patches.
            if *prev_end == start {
                *prev_end = end;
                prev_content.to_mut().push_str(content);
                continue;
            }
        }
        coalesced.push((start, end, Cow::Borrowed(content)));
    }
    if coalesced.is_empty() {
        return None;
    }

    let title = match fix.applicability() {
        Applicability::Safe => "safe autofix",
        Applicability::Unsafe => "unsafe autofix",
        Applicability::DisplayOnly => "suggested fix",
    };

    // When a multi-edit fix combines a whole-line deletion with other edits, render each edit as
    // its own native `Snippet` element so `annotate_snippets` folding never hides the deletion.
    if has_full_line_deletion && coalesced.len() > 1 {
        let mut snippets = Vec::with_capacity(coalesced.len());
        for entry in &coalesced {
            snippets.push(build_patch_snippet(
                std::slice::from_ref(entry),
                source,
                index,
                first_line,
            )?);
        }
        return Some(Level::HELP.secondary_title(title).elements(snippets));
    }

    let snippet = build_patch_snippet(&coalesced, source, index, first_line)?;
    Some(Level::HELP.secondary_title(title).element(snippet))
}

fn evidence_notes<'a>(
    diag: &'a Diagnostic,
    summary: &'a CheckSummary,
    line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
) -> Vec<annotate_snippets::Message<'static>> {
    diag.evidence
        .iter()
        .map(|evidence| {
            let mut text = String::new();
            if let Some((start, _)) =
                resolve_text_range(&diag.path, evidence.range, &summary.sources, line_indices)
            {
                let _ = write!(text, "{}:{}: ", start.line, start.column);
            }
            text.push_str(&evidence.note);
            Level::NOTE.message(normalize_untrusted_str(&text.replace(['\n', '\r'], " ")))
        })
        .collect()
}

fn format_pretty(summary: &CheckSummary, options: FormatOptions) -> String {
    let renderer = if options.styled {
        Renderer::styled().decor_style(DecorStyle::Unicode)
    } else {
        Renderer::plain().decor_style(DecorStyle::Unicode)
    };
    let mut line_indices: FxHashMap<&PathBuf, LineIndex> = FxHashMap::default();
    let mut out = String::new();

    let marker_req = options.fix_mode.marker_applicability();
    for diag in &summary.diagnostics {
        let level = match diag.severity {
            Severity::Error => Level::ERROR,
            Severity::Warning => Level::WARNING,
            Severity::Info => Level::INFO,
            Severity::Hint => Level::HELP,
        };
        let title = if marker_req.is_some_and(|req| is_fix_applicable(diag, req)) {
            format!("[{}] [*] {}", diag.rule.id, diag.message)
        } else {
            format!("[{}] {}", diag.rule.id, diag.message)
        };
        let start = diag.range.start().to_usize();
        let end = diag.range.end().to_usize();

        let notes = evidence_notes(diag, summary, &mut line_indices);

        if let Some(source) = summary.sources.get(&diag.path)
            && start <= end
            && end <= source.len()
            && source.is_char_boundary(start)
            && source.is_char_boundary(end)
        {
            let index = line_indices
                .entry(&diag.path)
                .or_insert_with(|| LineIndex::from_source_text(source));
            let start_line = index.line_index(diag.range.start()).get();
            let end_line = index.line_index(diag.range.end()).get();
            let win_start_line = start_line.saturating_sub(2).max(1);
            let win_end_line = (end_line + 2).min(index.line_count());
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
                let mut groups = vec![
                    level
                        .primary_title(title)
                        .element(
                            Snippet::source(window)
                                .line_start(win_start_line)
                                .path(&path_str)
                                .annotation(AnnotationKind::Primary.span(rel_start..rel_end)),
                        )
                        .elements(notes),
                ];
                if options.show_fixes
                    && let Some(fix) = &diag.fix
                    && let Some(suggestion) = build_fix_suggestion_group(fix, source, index, 1)
                {
                    groups.push(suggestion);
                }
                let _ = writeln!(out, "{}", renderer.render(&groups));
                continue;
            }
        }

        if notes.is_empty() {
            let _ = writeln!(
                out,
                "{}:{}:{}: {title}",
                diag.path.display(),
                diag.location.line,
                diag.location.column
            );
        } else {
            let origin = Origin::path(normalize_untrusted_str(&diag.path.to_string_lossy()))
                .line(diag.location.line.get())
                .char_column(diag.location.column.get());
            let group = level.primary_title(title).element(origin).elements(notes);
            let _ = writeln!(out, "{}", renderer.render(&[group]));
        }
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

pub(crate) fn is_python_identifier(s: &str) -> bool {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppliedFixRecord {
    pub rule: &'static str,
    pub severity: Severity,
    pub range: TextRange,
}

pub(crate) struct AppliedPass {
    pub source: String,
    pub applied: usize,
    pub edits: Vec<Edit>,
    pub records: Vec<AppliedFixRecord>,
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
    let mut applied_records: Vec<AppliedFixRecord> = Vec::new();

    let required_applicability = if include_unsafe {
        Applicability::Unsafe
    } else {
        Applicability::Safe
    };

    for diag in diagnostics {
        let Some(fix) = &diag.fix else {
            continue;
        };
        if !fix.applies(required_applicability) {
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
        applied_records.push(AppliedFixRecord {
            rule: diag.rule.id,
            severity: diag.severity,
            range: diag.range,
        });
    }

    if accepted_edits.is_empty() {
        return AppliedPass {
            source: source.to_string(),
            applied: 0,
            edits: Vec::new(),
            records: Vec::new(),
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
        records: applied_records,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ruff_source_file::{LineColumn, OneIndexed};
    use ruff_text_size::TextSize;

    use super::*;
    use crate::FixWarning;
    use crate::rules::arch::reindex_is_default::RULE;

    fn make_diag(fix: Fix) -> Diagnostic {
        Diagnostic {
            evidence: Vec::new(),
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

    fn evidence_summary() -> CheckSummary {
        let source = "x = 0\né = x\n";
        let path = PathBuf::from("test.py");
        let mut summary = CheckSummary::default();
        summary.diagnostics.push(Diagnostic::new(
            &RULE,
            &path,
            TextRange::new(0.into(), 1.into()),
            LineIndex::from_source_text(source).line_column(0.into(), source),
            "finding",
        ));
        summary.sources.insert(path, source.to_string());
        summary
    }

    #[test]
    fn evidence_is_optional_and_resolves_each_source_independently() {
        use serde_json::json;

        let mut summary = evidence_summary();
        assert_eq!(
            format_json(&summary),
            r#"[
  {
    "kind": "diagnostic",
    "rule": "arch/reindex-is-default",
    "pack": "arch",
    "severity": "warning",
    "path": "test.py",
    "line": 1,
    "column": 1,
    "start": 0,
    "end": 1,
    "message": "finding",
    "fixable": false
  }
]
"#
        );
        let note =
            |start: u32, text: &str| Evidence::note(TextRange::at(start.into(), 1.into()), text);
        summary.diagnostics[0].evidence = vec![
            note(11, "assignment"),
            note(7, "inside UTF-8"),
            note(99, "past EOF"),
        ];
        let json: serde_json::Value =
            serde_json::from_str(&format_json(&summary)).expect("valid JSON");
        let evidence = &json[0]["evidence"];
        assert_eq!(
            evidence[0],
            json!({
                "kind": "note", "note": "assignment", "start": 11, "end": 12,
                "location": {"line": 2, "column": 5}, "end_location": {"line": 2, "column": 6}
            })
        );
        assert_eq!(evidence[1], json!({"kind": "note", "note": "inside UTF-8"}));
        assert_eq!(evidence[2], json!({"kind": "note", "note": "past EOF"}));
        let pretty = format_diagnostics(&summary, OutputFormat::Pretty, true);
        assert!(pretty.contains('\x1b'));
        assert!(pretty.contains("2:5: assignment"), "{pretty}");

        summary.sources.clear();
        let fallback = format_pretty(&summary, FormatOptions::default());
        assert!(fallback.contains("test.py:1:1"), "{fallback}");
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

    #[test]
    fn statistics_track_mixed_fixability_and_handle_empty_summary() {
        use crate::rules::pandas::apply_pd_series::RULE as PANDAS_RULE;

        let empty = CheckSummary::default();
        assert_eq!(format_statistics(&empty, OutputFormat::Pretty), "");
        assert_eq!(format_statistics(&empty, OutputFormat::Json).trim(), "[]");

        let make = |rule: &'static RuleMeta, fixable: bool| Diagnostic {
            evidence: Vec::new(),
            rule,
            severity: rule.severity,
            path: PathBuf::from("a.py"),
            range: TextRange::new(TextSize::from(0), TextSize::from(1)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::MIN,
            },
            message: String::new(),
            fix: fixable
                .then(|| Fix::safe_edit(Edit::insertion("x".to_string(), TextSize::from(0)))),
        };

        let summary = CheckSummary {
            diagnostics: vec![
                make(&PANDAS_RULE, true),
                make(&PANDAS_RULE, false),
                make(&RULE, false),
            ],
            ..CheckSummary::default()
        };

        let stats = compute_statistics(&summary.diagnostics);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[0].rule, "pandas/apply-pd-series");
        assert_eq!(stats[0].count, 2);
        assert_eq!(stats[0].fixable, 1);
        assert_eq!(stats[1].rule, "arch/reindex-is-default");
        assert_eq!(stats[1].count, 1);
        assert_eq!(stats[1].fixable, 0);
    }

    #[test]
    fn json_format_serializes_display_only_and_handles_missing_source_safely() {
        let mut summary = CheckSummary::default();
        let edit = Edit::range_deletion(TextRange::new(TextSize::from(0), TextSize::from(4)));
        summary.diagnostics.push(Diagnostic {
            evidence: Vec::new(),
            rule: &RULE,
            severity: RULE.severity,
            path: PathBuf::from("virtual.py"),
            range: TextRange::new(TextSize::from(0), TextSize::from(4)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::MIN,
            },
            message: "display only".to_string(),
            fix: Some(Fix::display_only_edit(edit)),
        });
        // Without `summary.sources`, `location`/`end_location` are omitted safely with zero panic.
        let rendered = format_diagnostics(&summary, OutputFormat::Json, false);
        let parsed: serde_json::Value = serde_json::from_str(&rendered).expect("valid json");
        assert_eq!(parsed[0]["fix"]["applicability"], "display-only");
        assert_eq!(parsed[0]["fix"]["edits"][0]["start"], 0);
        assert_eq!(parsed[0]["fix"]["edits"][0]["end"], 4);
        assert_eq!(parsed[0]["fix"]["edits"][0]["content"], "");
        assert!(parsed[0]["fix"]["edits"][0].get("location").is_none());
        assert!(parsed[0]["fix"]["edits"][0].get("end_location").is_none());
    }

    #[test]
    fn pretty_show_fixes_handles_full_line_prefix_replacement_and_multi_edit_deletion() {
        let source = "a = 1\nb = 2\n";
        let path = PathBuf::from("edge.py");
        let mut summary = CheckSummary::default();
        summary.sources.insert(path.clone(), source.to_string());
        // Full-line replacement ending in `\n` that shares `"a = 1\n"` as prefix before EOF.
        let edit = Edit::range_replacement(
            "a = 1\nc = 3\n".to_string(),
            TextRange::new(TextSize::from(0), TextSize::from(6)),
        );
        summary.diagnostics.push(Diagnostic {
            evidence: Vec::new(),
            rule: &RULE,
            severity: RULE.severity,
            path: path.clone(),
            range: TextRange::new(TextSize::from(0), TextSize::from(5)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::MIN,
            },
            message: "prefix replacement".to_string(),
            fix: Some(Fix::safe_edit(edit)),
        });
        // Multi-edit fix mixing an insertion on line 1 with a whole-line deletion on line 2.
        summary.diagnostics.push(Diagnostic {
            evidence: Vec::new(),
            rule: &RULE,
            severity: RULE.severity,
            path,
            range: TextRange::new(TextSize::from(6), TextSize::from(11)),
            location: LineColumn {
                line: OneIndexed::from_zero_indexed(1),
                column: OneIndexed::MIN,
            },
            message: "insert and delete".to_string(),
            fix: Some(Fix::safe_edits(
                Edit::insertion("# head\n".to_string(), TextSize::from(0)),
                [Edit::range_deletion(TextRange::new(
                    TextSize::from(6),
                    TextSize::from(12),
                ))],
            )),
        });
        let rendered = format_diagnostics_with_options(
            &summary,
            OutputFormat::Pretty,
            FormatOptions {
                styled: false,
                show_fixes: true,
                fix_mode: FixDisplayMode::default(),
            },
        );
        assert!(rendered.contains("c = 3"), "{rendered}");
        assert!(rendered.contains("- b = 2"), "{rendered}");
    }

    #[test]
    fn fix_hints_and_markers_follow_ruff_tri_state_and_fix_mode() {
        use crate::rules::pandas::apply_pd_series::RULE as PANDAS_RULE;

        let make = |rule: &'static RuleMeta, fix: Option<Fix>| Diagnostic {
            evidence: Vec::new(),
            rule,
            severity: rule.severity,
            path: PathBuf::from("a.py"),
            range: TextRange::new(TextSize::from(0), TextSize::from(1)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::MIN,
            },
            message: "msg".to_string(),
            fix,
        };
        let safe = || Some(Fix::safe_edit(Edit::insertion("x".to_string(), 0.into())));
        let unsafe_fix = || Some(Fix::unsafe_edit(Edit::insertion("y".to_string(), 0.into())));
        let display_only = || {
            Some(Fix::display_only_edit(Edit::insertion(
                "z".to_string(),
                0.into(),
            )))
        };

        let mixed = CheckSummary {
            diagnostics: vec![
                make(&RULE, safe()),
                make(&PANDAS_RULE, unsafe_fix()),
                make(&PANDAS_RULE, unsafe_fix()),
                make(&PANDAS_RULE, display_only()),
            ],
            ..CheckSummary::default()
        };

        // Hint (unset): safe gets [*], unsafe advertised with plural noun, DisplayOnly ignored.
        assert_eq!(
            format_fix_hint(&mixed, FixDisplayMode::Check(UnsafeFixesMode::Hint)),
            "[*] 1 fixable with `--fix` (2 unsafe fixes available with `--fix --unsafe-fixes`).\n"
        );
        // Disabled (`unsafe-fixes = false`): unsafe hint suppressed.
        assert_eq!(
            format_fix_hint(&mixed, FixDisplayMode::Check(UnsafeFixesMode::Disabled)),
            "[*] 1 fixable with `--fix`.\n"
        );
        // Enabled (`--unsafe-fixes` or `unsafe-fixes = true`): safe + unsafe counted together.
        assert_eq!(
            format_fix_hint(&mixed, FixDisplayMode::Check(UnsafeFixesMode::Enabled)),
            "[*] 3 fixable with `--fix`.\n"
        );
        // Fix mode suppresses `--fix` hint even if a safe fix remained; unsafe hint only in Hint mode.
        assert_eq!(
            format_fix_hint(&mixed, FixDisplayMode::Fix(UnsafeFixesMode::Hint)),
            "2 unsafe fixes available with `--fix --unsafe-fixes`.\n"
        );
        assert_eq!(
            format_fix_hint(&mixed, FixDisplayMode::Fix(UnsafeFixesMode::Disabled)),
            ""
        );
        assert_eq!(
            format_fix_hint(&mixed, FixDisplayMode::Fix(UnsafeFixesMode::Enabled)),
            ""
        );

        // Singular unsafe fix wording.
        let one_unsafe = CheckSummary {
            diagnostics: vec![make(&PANDAS_RULE, unsafe_fix())],
            ..CheckSummary::default()
        };
        assert_eq!(
            format_fix_hint(&one_unsafe, FixDisplayMode::Check(UnsafeFixesMode::Hint)),
            "1 unsafe fix available with `--fix --unsafe-fixes`.\n"
        );
        assert_eq!(
            format_fix_hint(
                &one_unsafe,
                FixDisplayMode::Check(UnsafeFixesMode::Disabled)
            ),
            ""
        );

        // Concise markers reflect FixDisplayMode.
        let concise_hint = format_diagnostics_with_options(
            &mixed,
            OutputFormat::Concise,
            FormatOptions {
                styled: false,
                show_fixes: false,
                fix_mode: FixDisplayMode::Check(UnsafeFixesMode::Hint),
            },
        );
        assert!(concise_hint.contains("[arch/reindex-is-default] [*] msg"));
        assert!(concise_hint.contains("[pandas/apply-pd-series] msg"));
        assert!(!concise_hint.contains("[pandas/apply-pd-series] [*]"));

        let concise_fix = format_diagnostics_with_options(
            &mixed,
            OutputFormat::Concise,
            FormatOptions {
                styled: false,
                show_fixes: false,
                fix_mode: FixDisplayMode::Fix(UnsafeFixesMode::Hint),
            },
        );
        assert!(!concise_fix.contains("[*]"), "{concise_fix}");
    }

    #[test]
    fn statistics_text_markers_follow_fix_display_mode() {
        use crate::rules::pandas::apply_pd_series::RULE as PANDAS_RULE;

        let make = |rule: &'static RuleMeta, fix: Option<Fix>| Diagnostic {
            evidence: Vec::new(),
            rule,
            severity: rule.severity,
            path: PathBuf::from("a.py"),
            range: TextRange::new(TextSize::from(0), TextSize::from(1)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::MIN,
            },
            message: "msg".to_string(),
            fix,
        };
        let safe = || Some(Fix::safe_edit(Edit::insertion("x".to_string(), 0.into())));
        let unsafe_fix = || Some(Fix::unsafe_edit(Edit::insertion("y".to_string(), 0.into())));

        let one_unsafe = CheckSummary {
            diagnostics: vec![make(&PANDAS_RULE, unsafe_fix())],
            ..CheckSummary::default()
        };
        let partial_stats = CheckSummary {
            diagnostics: vec![
                make(&RULE, safe()),
                make(&RULE, None),
                make(&PANDAS_RULE, unsafe_fix()),
            ],
            ..CheckSummary::default()
        };
        let stats_hint = format_statistics_with_fix_mode(
            &partial_stats,
            OutputFormat::Concise,
            FixDisplayMode::Check(UnsafeFixesMode::Hint),
        );
        assert!(
            stats_hint.contains("arch/reindex-is-default  [-]"),
            "{stats_hint}"
        );
        assert!(
            stats_hint.contains("pandas/apply-pd-series   [ ]"),
            "{stats_hint}"
        );

        let stats_enabled = format_statistics_with_fix_mode(
            &partial_stats,
            OutputFormat::Concise,
            FixDisplayMode::Check(UnsafeFixesMode::Enabled),
        );
        assert!(
            stats_enabled.contains("pandas/apply-pd-series   [*]"),
            "{stats_enabled}"
        );

        let stats_none_eligible = format_statistics_with_fix_mode(
            &one_unsafe,
            OutputFormat::Concise,
            FixDisplayMode::Check(UnsafeFixesMode::Hint),
        );
        assert!(
            !stats_none_eligible.contains("[ ]"),
            "{stats_none_eligible}"
        );
        assert!(
            !stats_none_eligible.contains("[*]"),
            "{stats_none_eligible}"
        );

        let stats_fix = format_statistics_with_fix_mode(
            &partial_stats,
            OutputFormat::Concise,
            FixDisplayMode::Fix(UnsafeFixesMode::Hint),
        );
        assert!(!stats_fix.contains("[-]"), "{stats_fix}");
        assert!(!stats_fix.contains("[ ]"), "{stats_fix}");
    }
}
