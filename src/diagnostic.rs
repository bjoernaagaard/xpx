use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};
use std::hash::BuildHasher;
use std::path::{Component, Path, PathBuf, Prefix};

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
use similar::TextDiff;

use crate::baseline::Comparison;
use crate::notebook::{NotebookMaps, ReportLocation, report_location};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
#[cfg(feature = "typed")]
use crate::types::{NominalClassFqn, TypeEvidence, TypeUncertainty};
use crate::{CheckSummary, FileDiff, FixWarning};

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub rule: &'static RuleMeta,
    pub severity: Severity,
    pub path: PathBuf,
    /// Byte range in the checked source. For notebooks, that is the concatenated Python cells.
    pub range: TextRange,
    /// Position of `range` in the same source. See [`report_location`] for notebooks.
    pub location: LineColumn,
    pub message: String,
    pub fix: Option<Fix>,
    pub(crate) impact: Option<Box<crate::upgrade::Impact>>,
    pub evidence: Vec<Evidence>,
}

/// A fact about a byte range in the checked source (concatenated Python for notebooks).
/// For a cross-file origin the producer supplies the range in the original file or cell.
#[derive(Debug, Clone)]
pub struct Evidence {
    pub range: TextRange,
    pub fact: Fact,
    pub origin: Option<EvidenceOrigin>,
}

/// Coordinates captured at inference time. The origin may have no findings of its own,
/// or its source may already have changed by the time fixes and reports are rendered.
#[derive(Debug, Clone)]
pub struct EvidenceOrigin {
    pub path: PathBuf,
    pub location: Option<LineColumn>,
    pub end_location: Option<LineColumn>,
    /// One-based cell number. When present, all positions are relative to this cell.
    pub cell: Option<usize>,
    pub cell_id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Fact {
    /// Source provenance that does not require the type engine.
    Note(String),
    #[cfg(feature = "typed")]
    Type(TypeEvidence),
}

impl Evidence {
    pub fn note(range: TextRange, note: &str) -> Self {
        Self::new(range, Fact::Note(note.into()))
    }

    pub fn new(range: TextRange, fact: Fact) -> Self {
        Self {
            range,
            fact,
            origin: None,
        }
    }

    #[must_use]
    pub fn with_origin(mut self, origin: EvidenceOrigin) -> Self {
        self.origin = Some(origin);
        self
    }
}

impl Diagnostic {
    /// Capture the same path convention for the finding and its origins
    /// before the working directory can change.
    #[cfg(feature = "typed")]
    pub(crate) fn relativize_origins(&mut self) {
        if self.path.is_relative() {
            for origin in self
                .evidence
                .iter_mut()
                .filter_map(|item| item.origin.as_mut())
            {
                if origin.path.is_absolute()
                    && let Ok(relative) = crate::baseline::git::relative_to_cwd(&origin.path)
                {
                    origin.path = relative;
                }
            }
        }
    }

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
            impact: None,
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
    Github,
    Sarif,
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
            Self::Github => "github",
            Self::Sarif => "sarif",
        }
    }

    /// Returns `true` for machine-readable / structured formats that include all errors and
    /// warnings directly on stdout rather than printing human chatter to stderr.
    #[inline]
    #[must_use]
    pub const fn is_structured(self) -> bool {
        matches!(self, Self::Json | Self::Github | Self::Sarif)
    }

    /// Returns `true` when rendering diagnostics benefits from captured source buffers
    /// (for code snippets, structured edit locations, or end-position `LineIndex` lookups).
    #[inline]
    #[must_use]
    pub const fn needs_sources(self) -> bool {
        matches!(self, Self::Pretty | Self::Json | Self::Github | Self::Sarif)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatOptions {
    pub styled: bool,
    pub show_fixes: bool,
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
    let stats = compute_statistics(&summary.diagnostics);
    match format {
        OutputFormat::Json => format_statistics_json(&stats, summary.comparison.as_ref()),
        OutputFormat::Pretty
        | OutputFormat::Concise
        | OutputFormat::Github
        | OutputFormat::Sarif => format_statistics_text(&stats),
    }
}

fn format_statistics_json(stats: &[RuleStatistic], comparison: Option<&Comparison>) -> String {
    #[derive(Serialize)]
    struct Report<'a> {
        summary: &'a Comparison,
        statistics: &'a [RuleStatistic],
    }
    let mut json = match comparison {
        Some(summary) => serde_json::to_string_pretty(&Report {
            summary,
            statistics: stats,
        }),
        None => serde_json::to_string_pretty(stats),
    }
    .unwrap_or_else(|_| "[]".to_string());
    json.push('\n');
    json
}

fn format_statistics_text(stats: &[RuleStatistic]) -> String {
    let Some(first) = stats.first() else {
        return String::new();
    };
    let count_width = first.count.to_string().len();
    let rule_width = stats.iter().map(|s| s.rule.len()).max().unwrap_or(1);
    let max_fixable = stats.iter().map(|s| s.fixable).max().unwrap_or(0);
    let fixable_width = max_fixable.to_string().len();

    let mut out = String::new();
    for stat in stats {
        let _ = writeln!(
            out,
            "{:>count_width$}  {:<rule_width$}  {:>fixable_width$} fixable  {}",
            stat.count, stat.rule, stat.fixable, stat.summary,
        );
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

#[cfg(feature = "typed")]
fn sorted_fqns(evidence: &TypeEvidence) -> Vec<&NominalClassFqn> {
    let mut names: Vec<_> = evidence.matched_fqns.iter().collect();
    names.sort_unstable();
    names.dedup();
    names
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JsonFact<'a> {
    Note {
        note: &'a str,
    },
    #[cfg(feature = "typed")]
    Type {
        matched: bool,
        uncertainty: TypeUncertainty,
        matched_fqns: Vec<&'a NominalClassFqn>,
        #[serde(skip_serializing_if = "Option::is_none")]
        display_summary: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<&'a str>,
    },
}

impl<'a> From<&'a Fact> for JsonFact<'a> {
    fn from(fact: &'a Fact) -> Self {
        match fact {
            Fact::Note(note) => Self::Note { note },
            #[cfg(feature = "typed")]
            Fact::Type(evidence) => Self::Type {
                matched: evidence.matched,
                uncertainty: evidence.uncertainty,
                matched_fqns: sorted_fqns(evidence),
                display_summary: evidence
                    .display_summary
                    .as_deref()
                    .filter(|s| !s.is_empty()),
                note: evidence.note.as_deref().filter(|s| !s.is_empty()),
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct JsonEvidence<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<Cow<'a, str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<JsonLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_location: Option<JsonLocation>,
    #[serde(flatten)]
    fact: JsonFact<'a>,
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
    /// 1-based position among all notebook cells. `line`, `column`, `start` and `end` are relative
    /// to this cell when it is present.
    #[serde(skip_serializing_if = "Option::is_none")]
    cell: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell_id: Option<&'a str>,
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
        OutputFormat::Concise => format_concise(summary),
        OutputFormat::Json => format_json(summary),
        OutputFormat::Github => format_github(summary),
        OutputFormat::Sarif => format_sarif(summary),
    }
}

fn format_diff_header_path(path: &Path) -> Cow<'_, str> {
    let raw = path.to_string_lossy();
    if !raw.starts_with('"') && !raw.chars().any(char::is_control) {
        return raw;
    }
    let mut quoted = String::with_capacity(raw.len() + 2);
    quoted.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            c if c.is_control() => {
                let mut utf8 = [0u8; 4];
                for b in c.encode_utf8(&mut utf8).as_bytes() {
                    let _ = write!(quoted, "\\{b:03o}");
                }
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    Cow::Owned(quoted)
}

#[must_use]
pub fn format_diffs(diffs: &[FileDiff]) -> String {
    let mut out = String::new();
    for file_diff in diffs {
        if file_diff.original == file_diff.fixed {
            continue;
        }
        let path_str = format_diff_header_path(&file_diff.path);
        // Split strictly on `\n` and emit missing-newline markers whenever a hunk line does not
        // end with `\n` (including bare `\r` at EOF, which `similar`'s default `Display` treats as
        // a newline terminator and leaves without `\n`).
        let old: Vec<&str> = file_diff.original.split_inclusive('\n').collect();
        let new: Vec<&str> = file_diff.fixed.split_inclusive('\n').collect();
        let diff = TextDiff::configure()
            .newline_terminated(true)
            .diff_slices(&old, &new);
        let mut header_written = false;
        for hunk in diff.unified_diff().iter_hunks() {
            if !header_written {
                let _ = writeln!(out, "--- {path_str}");
                let _ = writeln!(out, "+++ {path_str}");
                header_written = true;
            }
            let _ = writeln!(out, "{}", hunk.header());
            for change in hunk.iter_changes() {
                let value = change.value();
                let _ = write!(out, "{}{value}", change.tag());
                if !value.ends_with('\n') {
                    out.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
    }
    out
}

#[must_use]
pub fn format_fix_summary(summary: &CheckSummary, preview: bool) -> String {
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
    let verb = if preview { "Would fix" } else { "Fixed" };
    let _ = writeln!(out, "{verb} {} issue(s):", summary.fixes_applied);
    if let Some(&(_, max_count)) = counts.first() {
        let count_width = max_count.to_string().len();
        for (rule, count) in counts {
            let _ = writeln!(out, "  {count:>count_width$}  {rule}");
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum GithubEscapeMode {
    Data,
    Property,
}

struct GithubEscaper<'a> {
    out: &'a mut String,
    mode: GithubEscapeMode,
}

impl<'a> GithubEscaper<'a> {
    fn data(out: &'a mut String) -> Self {
        Self {
            out,
            mode: GithubEscapeMode::Data,
        }
    }

    fn property(out: &'a mut String) -> Self {
        Self {
            out,
            mode: GithubEscapeMode::Property,
        }
    }
}

impl fmt::Write for GithubEscaper<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            match ch {
                '%' => self.out.push_str("%25"),
                '\r' => self.out.push_str("%0D"),
                '\n' => self.out.push_str("%0A"),
                ':' if matches!(self.mode, GithubEscapeMode::Property) => {
                    self.out.push_str("%3A");
                }
                ',' if matches!(self.mode, GithubEscapeMode::Property) => {
                    self.out.push_str("%2C");
                }
                _ => self.out.push(ch),
            }
        }
        Ok(())
    }
}

fn github_file_property(path: &Path) -> Cow<'_, Path> {
    if path.as_os_str() == "-" || path.is_absolute() {
        return Cow::Borrowed(path);
    }
    match std::path::absolute(path) {
        Ok(abs) => Cow::Owned(abs),
        Err(_) => Cow::Borrowed(path),
    }
}

impl FixWarning {
    fn cell_location<'a>(&self, notebooks: &'a NotebookMaps) -> Option<ReportLocation<'a>> {
        let location = LineColumn {
            line: OneIndexed::new(self.line?)?,
            column: OneIndexed::MIN,
        };
        let shown = report_location(notebooks, &self.path, location);
        shown.cell.map(|_| shown)
    }

    pub fn display<'a>(&'a self, notebooks: &'a NotebookMaps) -> impl fmt::Display + 'a {
        fmt::from_fn(move |f| {
            let Some(ReportLocation {
                cell: Some(cell),
                location,
                ..
            }) = self.cell_location(notebooks)
            else {
                return write!(f, "{self}");
            };
            write!(f, "{}:cell {cell}:{}: ", self.path.display(), location.line)?;
            if let Some(rule) = self.rule {
                write!(f, "[{rule}] ")?;
            }
            f.write_str(&self.message)
        })
    }
}

fn format_github(summary: &CheckSummary) -> String {
    let mut out = String::new();
    let mut line_indices: FxHashMap<&PathBuf, LineIndex> = FxHashMap::default();

    for err in &summary.io_errors {
        let prop_path = github_file_property(&err.path);
        out.push_str("::error file=");
        let _ = write!(GithubEscaper::property(&mut out), "{}", prop_path.display());
        out.push_str(",title=xpx (io-error)::");
        let _ = write!(
            GithubEscaper::data(&mut out),
            "{}: io error: {}",
            err.path.display(),
            err.message
        );
        out.push('\n');
    }

    for err in &summary.syntax_errors {
        let prop_path = github_file_property(&err.path);
        let shown = report_location(&summary.notebooks, &err.path, err.location);
        out.push_str("::error file=");
        let _ = write!(GithubEscaper::property(&mut out), "{}", prop_path.display());
        // Cell lines do not match lines of the notebook file, so only the message names them.
        if shown.cell.is_none() {
            let _ = write!(
                out,
                ",line={},col={}",
                err.location.line, err.location.column
            );
        }
        out.push_str(",title=xpx (syntax-error)::");
        let _ = write!(
            GithubEscaper::data(&mut out),
            "{}:{shown}: syntax error: {}",
            err.path.display(),
            err.message
        );
        out.push('\n');
    }

    for warning in &summary.fix_warnings {
        let prop_path = github_file_property(&warning.path);
        out.push_str("::warning file=");
        let _ = write!(GithubEscaper::property(&mut out), "{}", prop_path.display());
        if let Some(line) = warning.line
            && !summary.notebooks.contains_key(&warning.path)
        {
            let _ = write!(out, ",line={line}");
        }
        out.push_str(",title=xpx (");
        let _ = write!(
            GithubEscaper::property(&mut out),
            "{}",
            warning.rule.unwrap_or("fix-warning")
        );
        out.push_str(")::");
        let _ = write!(
            GithubEscaper::data(&mut out),
            "{}",
            warning.display(&summary.notebooks)
        );
        out.push('\n');
    }

    for diag in &summary.diagnostics {
        write_github_diagnostic(&mut out, diag, summary, &mut line_indices);
    }

    if let Some(report) = &summary.comparison {
        let _ = writeln!(out, "::notice title=xpx::{report}");
        if let Some(warning) = &report.warning {
            let _ = writeln!(out, "::warning title=xpx::{warning}");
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

#[derive(Default)]
struct EvidenceSpan<'a> {
    path: Option<&'a Path>,
    range: Option<TextRange>,
    cell: Option<usize>,
    cell_id: Option<&'a str>,
    location: Option<LineColumn>,
    end_location: Option<LineColumn>,
}

impl Evidence {
    fn span<'a>(
        &'a self,
        diag: &'a Diagnostic,
        summary: &'a CheckSummary,
        line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
    ) -> EvidenceSpan<'a> {
        if let Some(origin) = &self.origin {
            return EvidenceSpan {
                path: Some(&origin.path),
                range: (origin.cell.is_some()
                    || !crate::notebook::has_notebook_extension(&origin.path))
                .then_some(self.range),
                cell: origin.cell,
                cell_id: origin.cell_id.as_deref(),
                location: origin.location,
                end_location: origin.end_location,
            };
        }

        let path = &diag.path;
        let notebook = summary.notebooks.get(path);
        if notebook.is_none() && crate::notebook::has_notebook_extension(path) {
            return EvidenceSpan::default();
        }
        let Some((start, end)) =
            resolve_text_range(path, self.range, &summary.sources, line_indices)
        else {
            // Only uncaptured scripts have usable byte offsets without resolved locations.
            return EvidenceSpan {
                range: (notebook.is_none() && !summary.sources.contains_key(path))
                    .then_some(self.range),
                ..EvidenceSpan::default()
            };
        };
        let base = if let Some(map) = notebook {
            let Some(cell) = map
                .cell_range(self.range.start())
                .filter(|cell| cell.contains_range(self.range))
            else {
                return EvidenceSpan::default();
            };
            cell.start()
        } else {
            TextSize::new(0)
        };
        let shown = report_location(&summary.notebooks, path, start);
        EvidenceSpan {
            path: None,
            range: Some(self.range - base),
            cell: shown.cell.map(OneIndexed::get),
            cell_id: shown.cell_id,
            location: Some(shown.location),
            end_location: Some(report_location(&summary.notebooks, path, end).location),
        }
    }

    fn json<'a>(
        &'a self,
        diag: &'a Diagnostic,
        summary: &'a CheckSummary,
        line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
    ) -> JsonEvidence<'a> {
        let span = self.span(diag, summary, line_indices);
        JsonEvidence {
            path: span.path.map(Path::to_string_lossy),
            cell: span.cell,
            cell_id: span.cell_id,
            start: span.range.map(|range| range.start().to_u32()),
            end: span.range.map(|range| range.end().to_u32()),
            location: span.location.map(Into::into),
            end_location: span.end_location.map(Into::into),
            fact: JsonFact::from(&self.fact),
        }
    }
}

fn write_github_diagnostic<'a>(
    out: &mut String,
    diag: &'a Diagnostic,
    summary: &CheckSummary,
    line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
) {
    let level = match diag.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info | Severity::Hint => "notice",
    };
    let prop_path = github_file_property(&diag.path);
    let _ = write!(out, "::{level} file=");
    let _ = write!(GithubEscaper::property(out), "{}", prop_path.display());

    let (start_loc, end_loc) =
        match resolve_text_range(&diag.path, diag.range, &summary.sources, line_indices) {
            Some((start, end)) => (start, Some(end)),
            None => (diag.location, None),
        };
    let start_line = start_loc.line.get();
    let start_col = start_loc.column.get();
    let shown = report_location(&summary.notebooks, &diag.path, start_loc);

    // GitHub Actions forbids `col` / `endColumn` on multi-line annotations (`line != endLine`).
    match end_loc {
        // Cell lines do not match lines of the notebook file, so only the message names them.
        _ if shown.cell.is_some() => {}
        Some(end) if end.line == start_loc.line => {
            let _ = write!(
                out,
                ",line={start_line},col={start_col},endLine={},endColumn={}",
                end.line.get(),
                end.column.get()
            );
        }
        Some(end) => {
            let _ = write!(out, ",line={start_line},endLine={}", end.line.get());
        }
        None => {
            let _ = write!(out, ",line={start_line},col={start_col}");
        }
    }

    out.push_str(",title=xpx (");
    let _ = write!(GithubEscaper::property(out), "{}", diag.rule.id);
    out.push_str(")::");
    let _ = write!(
        GithubEscaper::data(out),
        "{}:{shown}: [{}] {}",
        diag.path.display(),
        diag.rule.id,
        diag.message
    );
    out.push('\n');
}

const SARIF_SCHEMA_URI: &str = "https://json.schemastore.org/sarif-2.1.0.json";
const SARIF_VERSION: &str = "2.1.0";
const XPX_INFORMATION_URI: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
enum SarifLevel {
    Note,
    Warning,
    Error,
}

impl From<Severity> for SarifLevel {
    fn from(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Info | Severity::Hint => Self::Note,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLog<'a> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    version: &'static str,
    runs: [SarifRun<'a>; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRun<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<&'a Comparison>,
    tool: SarifTool,
    column_kind: &'static str,
    newline_sequences: [&'static str; 3],
    invocations: [SarifInvocation<'a>; 1],
    results: Vec<SarifResult<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifTool {
    driver: SarifDriver,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifDriver {
    name: &'static str,
    version: &'static str,
    information_uri: &'static str,
    rules: Vec<SarifRuleDescriptor>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notifications: Vec<SarifNotificationDescriptor>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRuleDescriptor {
    id: &'static str,
    name: &'static str,
    short_description: SarifMessage<'static>,
    full_description: SarifMessage<'static>,
    help: SarifMessage<'static>,
    default_configuration: SarifReportingConfiguration,
    properties: SarifRuleProperties,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifNotificationDescriptor {
    id: &'static str,
    short_description: SarifMessage<'static>,
    default_configuration: SarifReportingConfiguration,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifReportingConfiguration {
    level: SarifLevel,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRuleProperties {
    pack: &'static str,
    fix_safety: FixSafety,
    tags: [&'static str; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifInvocation<'a> {
    execution_successful: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_execution_notifications: Vec<SarifNotification<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifNotification<'a> {
    descriptor: SarifDescriptorReference,
    level: SarifLevel,
    message: SarifMessage<'a>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    locations: Vec<SarifLocation>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifDescriptorReference {
    id: &'static str,
    index: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResult<'a> {
    rule_id: &'static str,
    rule_index: usize,
    level: SarifLevel,
    message: SarifMessage<'a>,
    locations: [SarifLocation; 1],
    partial_fingerprints: SarifPartialFingerprints,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifMessage<'a> {
    text: Cow<'a, str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLocation {
    physical_location: SarifPhysicalLocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    logical_locations: Option<[SarifLogicalLocation; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<SarifCellProperties>,
}

impl SarifLocation {
    fn in_file(uri: String, region: Option<SarifRegion>) -> Self {
        Self {
            physical_location: SarifPhysicalLocation {
                artifact_location: SarifArtifactLocation { uri },
                region,
            },
            logical_locations: None,
            properties: None,
        }
    }

    /// Location in a notebook cell. A SARIF `region` describes the notebook's JSON text, so exact
    /// cell coordinates go in `properties` and `region` is only a fallback for the file.
    fn in_cell(
        uri: String,
        region: Option<SarifRegion>,
        start: ReportLocation<'_>,
        start_column: Option<usize>,
        end: Option<LineColumn>,
    ) -> Self {
        let mut location = Self::in_file(uri, region);
        if let Some(cell) = start.cell {
            location.logical_locations = Some([SarifLogicalLocation {
                name: format!("cell {cell}"),
            }]);
            location.properties = Some(SarifCellProperties {
                cell: cell.get(),
                cell_id: start.cell_id.map(str::to_string),
                start_line: start.location.line.get(),
                start_column,
                end_line: end.map(|end| end.line.get()),
                end_column: end.map(|end| end.column.get()),
            });
        }
        location
    }
}

#[derive(Serialize)]
struct SarifLogicalLocation {
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifCellProperties {
    cell: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell_id: Option<String>,
    start_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_column: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPhysicalLocation {
    artifact_location: SarifArtifactLocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<SarifRegion>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifArtifactLocation {
    uri: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRegion {
    start_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_column: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPartialFingerprints {
    primary_location_line_hash: String,
}

/// Escapes literal `{` and `}` in SARIF message strings per OASIS SARIF 2.1.0 §3.11.5.
fn escape_sarif_message_text(text: &str) -> Cow<'_, str> {
    if !text.contains(['{', '}']) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len() + 4);
    for ch in text.chars() {
        match ch {
            '{' => escaped.push_str("{{"),
            '}' => escaped.push_str("}}"),
            _ => escaped.push(ch),
        }
    }
    Cow::Owned(escaped)
}

fn sarif_message(text: &str) -> SarifMessage<'_> {
    SarifMessage {
        text: escape_sarif_message_text(text),
    }
}

fn sarif_owned_message(text: String) -> SarifMessage<'static> {
    if !text.contains(['{', '}']) {
        return SarifMessage {
            text: Cow::Owned(text),
        };
    }
    SarifMessage {
        text: Cow::Owned(escape_sarif_message_text(&text).into_owned()),
    }
}

fn push_percent_encoded_bytes(bytes: &[u8], out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[usize::from(byte >> 4)] as char);
            out.push(HEX[usize::from(byte & 0x0f)] as char);
        }
    }
}

fn push_percent_encoded_os_str(segment: &std::ffi::OsStr, out: &mut String) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        push_percent_encoded_bytes(segment.as_bytes(), out);
    }
    #[cfg(not(unix))]
    {
        push_percent_encoded_bytes(segment.to_string_lossy().as_bytes(), out);
    }
}

pub(crate) fn canonicalize_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut suffix: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cursor = path;
    loop {
        if let Ok(resolved) = std::fs::canonicalize(cursor) {
            let mut full = resolved;
            for part in suffix.into_iter().rev() {
                full.push(part);
            }
            return Some(full);
        }
        let name = cursor.file_name()?;
        suffix.push(name);
        cursor = cursor.parent()?;
    }
}

fn canonicalize_parent_preserving_leaf(path: &Path) -> Option<PathBuf> {
    let leaf = path.file_name()?;
    let parent = path.parent()?;
    Some(canonicalize_existing_ancestor(parent)?.join(leaf))
}

fn encode_relative_uri(path: &Path) -> String {
    let mut out = String::new();
    for comp in path.components() {
        match comp {
            Component::Normal(s) => {
                if !out.is_empty() {
                    out.push('/');
                }
                push_percent_encoded_os_str(s, &mut out);
            }
            Component::ParentDir => {
                if !out.is_empty() {
                    out.push('/');
                }
                out.push_str("..");
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    if out.is_empty() {
        out.push('.');
    }
    out
}

fn encode_file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    let mut has_authority = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                    out.push('/');
                    out.push(char::from(drive));
                    out.push(':');
                }
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    has_authority = true;
                    push_percent_encoded_os_str(server, &mut out);
                    out.push('/');
                    push_percent_encoded_os_str(share, &mut out);
                }
                _ => {
                    out.push('/');
                    push_percent_encoded_os_str(prefix.as_os_str(), &mut out);
                }
            },
            Component::RootDir => {
                if !has_authority || !out.ends_with('/') {
                    out.push('/');
                }
            }
            Component::Normal(s) => {
                if out == "file://" || !out.ends_with('/') {
                    out.push('/');
                }
                push_percent_encoded_os_str(s, &mut out);
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    out
}

fn sarif_artifact_uri(path: &Path, cwd: Option<&Path>, canonical_cwd: Option<&Path>) -> String {
    if path.as_os_str() == "-" {
        return "-".to_string();
    }

    let resolved = if path.is_relative() {
        if !path
            .components()
            .any(|comp| matches!(comp, Component::ParentDir))
        {
            return encode_relative_uri(&crate::config::resolve_existing_or_lexical(path));
        }
        match cwd {
            Some(cwd_dir) => crate::config::resolve_existing_or_lexical(&cwd_dir.join(path)),
            None => return encode_relative_uri(&crate::config::resolve_existing_or_lexical(path)),
        }
    } else {
        crate::config::resolve_existing_or_lexical(path)
    };

    if let Some(cwd_dir) = cwd
        && let Ok(rel) = resolved.strip_prefix(cwd_dir)
    {
        return encode_relative_uri(rel);
    }
    if let Some(canon_cwd) = canonical_cwd
        && let Ok(rel) = resolved.strip_prefix(canon_cwd)
    {
        return encode_relative_uri(rel);
    }
    let canonical = canonicalize_parent_preserving_leaf(&resolved);
    if let Some(canon_cwd) = canonical_cwd
        && let Some(ref canon_path) = canonical
        && let Ok(rel) = canon_path.strip_prefix(canon_cwd)
    {
        return encode_relative_uri(rel);
    }
    encode_file_uri(canonical.as_deref().unwrap_or(&resolved))
}

fn cached_sarif_uri<'a>(
    path: &'a PathBuf,
    cwd: Option<&Path>,
    canonical_cwd: Option<&Path>,
    uri_cache: &mut FxHashMap<&'a PathBuf, String>,
) -> String {
    uri_cache
        .entry(path)
        .or_insert_with(|| sarif_artifact_uri(path, cwd, canonical_cwd))
        .clone()
}

pub(crate) fn fnv1a_64_update(mut hash: u64, bytes: &[u8]) -> u64 {
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn sarif_line_hash(rule_id: &str, uri: &str, fingerprint_text: &str) -> u64 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    let hash = fnv1a_64_update(FNV_OFFSET_BASIS, rule_id.as_bytes());
    let hash = fnv1a_64_update(hash, &[0]);
    let hash = fnv1a_64_update(hash, uri.as_bytes());
    let hash = fnv1a_64_update(hash, &[0]);
    fnv1a_64_update(hash, fingerprint_text.as_bytes())
}

fn primary_line_text<'a, S: BuildHasher>(
    path: &'a PathBuf,
    range: TextRange,
    sources: &'a HashMap<PathBuf, String, S>,
    line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
) -> Option<&'a str> {
    let source = sources.get(path)?;
    let start = range.start().to_usize();
    if start > source.len() || !source.is_char_boundary(start) {
        return None;
    }
    let index = line_indices
        .entry(path)
        .or_insert_with(|| LineIndex::from_source_text(source));
    let line = index.line_index(range.start());
    let line_range = index.line_range(line, source);
    source.get(line_range.start().to_usize()..line_range.end().to_usize())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SarifNotificationKind {
    FixWarning,
    IoError,
    SyntaxError,
}

impl SarifNotificationKind {
    const fn descriptor(self) -> SarifNotificationDescriptor {
        match self {
            Self::FixWarning => SarifNotificationDescriptor {
                id: "xpx/fix-warning",
                short_description: SarifMessage {
                    text: Cow::Borrowed("Skipped an autofix that produced invalid Python."),
                },
                default_configuration: SarifReportingConfiguration {
                    level: SarifLevel::Warning,
                },
            },
            Self::IoError => SarifNotificationDescriptor {
                id: "xpx/io-error",
                short_description: SarifMessage {
                    text: Cow::Borrowed("Failed to read or process an input file."),
                },
                default_configuration: SarifReportingConfiguration {
                    level: SarifLevel::Error,
                },
            },
            Self::SyntaxError => SarifNotificationDescriptor {
                id: "xpx/syntax-error",
                short_description: SarifMessage {
                    text: Cow::Borrowed("Failed to parse Python source due to a syntax error."),
                },
                default_configuration: SarifReportingConfiguration {
                    level: SarifLevel::Error,
                },
            },
        }
    }
}

fn build_sarif_notifications<'a>(
    summary: &'a CheckSummary,
    cwd: Option<&Path>,
    canonical_cwd: Option<&Path>,
    uri_cache: &mut FxHashMap<&'a PathBuf, String>,
) -> (Vec<SarifNotificationDescriptor>, Vec<SarifNotification<'a>>) {
    struct RawNotification<'a> {
        kind: SarifNotificationKind,
        level: SarifLevel,
        uri: String,
        line: Option<usize>,
        column: Option<usize>,
        cell: Option<ReportLocation<'a>>,
        message: SarifMessage<'a>,
    }

    let mut raw: Vec<RawNotification<'a>> = Vec::with_capacity(
        summary.io_errors.len() + summary.syntax_errors.len() + summary.fix_warnings.len(),
    );
    for err in &summary.io_errors {
        raw.push(RawNotification {
            kind: SarifNotificationKind::IoError,
            level: SarifLevel::Error,
            uri: cached_sarif_uri(&err.path, cwd, canonical_cwd, uri_cache),
            line: None,
            column: None,
            cell: None,
            message: sarif_message(&err.message),
        });
    }
    for err in &summary.syntax_errors {
        let shown = report_location(&summary.notebooks, &err.path, err.location);
        raw.push(RawNotification {
            kind: SarifNotificationKind::SyntaxError,
            level: SarifLevel::Error,
            uri: cached_sarif_uri(&err.path, cwd, canonical_cwd, uri_cache),
            line: Some(err.location.line.get()),
            column: Some(err.location.column.get()),
            cell: shown.cell.map(|_| shown),
            message: if shown.cell.is_some() {
                sarif_owned_message(format!("{shown}: {}", err.message))
            } else {
                sarif_message(&err.message)
            },
        });
    }
    for warning in &summary.fix_warnings {
        let message = match warning.rule {
            Some(rule) => sarif_owned_message(format!("[{rule}] {}", warning.message)),
            None => sarif_message(&warning.message),
        };
        raw.push(RawNotification {
            kind: SarifNotificationKind::FixWarning,
            level: SarifLevel::Warning,
            uri: cached_sarif_uri(&warning.path, cwd, canonical_cwd, uri_cache),
            line: warning.line.filter(|&line| line >= 1),
            column: None,
            cell: warning.cell_location(&summary.notebooks),
            message,
        });
    }
    raw.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.uri.cmp(&b.uri))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.column.cmp(&b.column))
            .then_with(|| a.message.text.cmp(&b.message.text))
    });

    let mut descriptor_indices: BTreeMap<SarifNotificationKind, usize> = BTreeMap::new();
    for item in &raw {
        descriptor_indices.entry(item.kind).or_insert(0);
    }
    let mut descriptors = Vec::with_capacity(descriptor_indices.len());
    for (idx, (&kind, slot)) in descriptor_indices.iter_mut().enumerate() {
        *slot = idx;
        descriptors.push(kind.descriptor());
    }

    let notifications = raw
        .into_iter()
        .map(|item| {
            let descriptor = item.kind.descriptor();
            let index = descriptor_indices
                .get(&item.kind)
                .copied()
                .unwrap_or_default();
            let location = match item.cell {
                Some(cell) => SarifLocation::in_cell(item.uri, None, cell, item.column, None),
                None => SarifLocation::in_file(
                    item.uri,
                    item.line.map(|start_line| SarifRegion {
                        start_line,
                        start_column: item.column,
                        end_line: None,
                        end_column: None,
                    }),
                ),
            };
            SarifNotification {
                descriptor: SarifDescriptorReference {
                    id: descriptor.id,
                    index,
                },
                level: item.level,
                message: item.message,
                locations: vec![location],
            }
        })
        .collect();

    (descriptors, notifications)
}

/// Message and location of a result, using cell coordinates for notebooks.
fn sarif_result_position<'a>(
    diag: &'a Diagnostic,
    notebooks: &NotebookMaps,
    uri: String,
    start: LineColumn,
    end: Option<LineColumn>,
) -> (SarifMessage<'a>, SarifLocation) {
    let shown = report_location(notebooks, &diag.path, start);
    if shown.cell.is_none() {
        let region = SarifRegion {
            start_line: start.line.get(),
            start_column: Some(start.column.get()),
            end_line: end.map(|end| end.line.get()),
            end_column: end.map(|end| end.column.get()),
        };
        return (
            sarif_message(&diag.message),
            SarifLocation::in_file(uri, Some(region)),
        );
    }
    // GitHub code scanning rejects results without a region, so point at the start of the file.
    let region = SarifRegion {
        start_line: 1,
        start_column: Some(1),
        end_line: None,
        end_column: None,
    };
    let end = end.map(|end| report_location(notebooks, &diag.path, end).location);
    (
        sarif_owned_message(format!("{shown}: {}", diag.message)),
        SarifLocation::in_cell(
            uri,
            Some(region),
            shown,
            Some(shown.location.column.get()),
            end,
        ),
    )
}

fn build_sarif_rules_and_results<'a>(
    summary: &'a CheckSummary,
    cwd: Option<&Path>,
    canonical_cwd: Option<&Path>,
    uri_cache: &mut FxHashMap<&'a PathBuf, String>,
) -> (Vec<SarifRuleDescriptor>, Vec<SarifResult<'a>>) {
    struct PreparedDiag<'a> {
        uri: String,
        start: LineColumn,
        end: Option<LineColumn>,
        base_hash: u64,
        diag: &'a Diagnostic,
    }

    let mut line_indices: FxHashMap<&PathBuf, LineIndex> = FxHashMap::default();
    let mut line_hash_cache: FxHashMap<(&PathBuf, OneIndexed, &'static str), u64> =
        FxHashMap::default();
    let mut prepared: Vec<PreparedDiag<'a>> = Vec::with_capacity(summary.diagnostics.len());

    for diag in &summary.diagnostics {
        let uri = cached_sarif_uri(&diag.path, cwd, canonical_cwd, uri_cache);
        let (start, end) =
            match resolve_text_range(&diag.path, diag.range, &summary.sources, &mut line_indices) {
                Some((s, e)) => (s, Some(e)),
                None => (diag.location, None),
            };
        let base_hash =
            if let Some(&cached) = line_hash_cache.get(&(&diag.path, start.line, diag.rule.id)) {
                cached
            } else if let Some(line) =
                primary_line_text(&diag.path, diag.range, &summary.sources, &mut line_indices)
            {
                let trimmed = line.strip_prefix('\u{feff}').unwrap_or(line).trim();
                let hash = sarif_line_hash(diag.rule.id, &uri, trimmed);
                line_hash_cache.insert((&diag.path, start.line, diag.rule.id), hash);
                hash
            } else {
                sarif_line_hash(diag.rule.id, &uri, &diag.message)
            };
        prepared.push(PreparedDiag {
            uri,
            start,
            end,
            base_hash,
            diag,
        });
    }

    prepared.sort_by(|a, b| {
        a.uri
            .cmp(&b.uri)
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.end.cmp(&b.end))
            .then_with(|| a.diag.rule.id.cmp(b.diag.rule.id))
            .then_with(|| a.diag.message.cmp(&b.diag.message))
    });

    let mut unique_rules: BTreeMap<&'static str, &'static RuleMeta> = BTreeMap::new();
    for item in &prepared {
        unique_rules
            .entry(item.diag.rule.id)
            .or_insert(item.diag.rule);
    }

    let mut rule_indices: FxHashMap<&'static str, usize> = FxHashMap::default();
    let mut rules = Vec::with_capacity(unique_rules.len());
    for (idx, (&rule_id, &meta)) in unique_rules.iter().enumerate() {
        rule_indices.insert(rule_id, idx);
        let summary_text = escape_sarif_message_text(meta.summary);
        rules.push(SarifRuleDescriptor {
            id: meta.id,
            name: meta.name,
            short_description: SarifMessage {
                text: summary_text.clone(),
            },
            full_description: SarifMessage {
                text: summary_text.clone(),
            },
            help: SarifMessage { text: summary_text },
            default_configuration: SarifReportingConfiguration {
                level: SarifLevel::from(meta.severity),
            },
            properties: SarifRuleProperties {
                pack: meta.pack.as_str(),
                fix_safety: meta.fix_safety,
                tags: [meta.pack.as_str()],
            },
        });
    }

    let mut occurrences: FxHashMap<(&'static str, &str, u64), usize> = FxHashMap::default();
    let mut occ_numbers = Vec::with_capacity(prepared.len());
    for item in &prepared {
        let occ = occurrences
            .entry((item.diag.rule.id, item.uri.as_str(), item.base_hash))
            .or_insert(0);
        *occ += 1;
        occ_numbers.push(*occ);
    }

    let results = prepared
        .into_iter()
        .zip(occ_numbers)
        .map(|(item, occ)| {
            let fingerprint = format!("{:016x}:{occ}", item.base_hash);
            let rule_index = rule_indices
                .get(item.diag.rule.id)
                .copied()
                .unwrap_or_default();
            let (message, location) = sarif_result_position(
                item.diag,
                &summary.notebooks,
                item.uri,
                item.start,
                item.end,
            );
            SarifResult {
                rule_id: item.diag.rule.id,
                rule_index,
                level: SarifLevel::from(item.diag.severity),
                message,
                locations: [location],
                partial_fingerprints: SarifPartialFingerprints {
                    primary_location_line_hash: fingerprint,
                },
            }
        })
        .collect();

    (rules, results)
}

fn format_sarif(summary: &CheckSummary) -> String {
    let cwd = std::env::current_dir().ok();
    let canonical_cwd = cwd
        .as_deref()
        .and_then(|dir| std::fs::canonicalize(dir).ok());
    let mut uri_cache: FxHashMap<&PathBuf, String> = FxHashMap::default();
    let (rules, results) = build_sarif_rules_and_results(
        summary,
        cwd.as_deref(),
        canonical_cwd.as_deref(),
        &mut uri_cache,
    );
    let (notifications, tool_execution_notifications) = build_sarif_notifications(
        summary,
        cwd.as_deref(),
        canonical_cwd.as_deref(),
        &mut uri_cache,
    );
    let execution_successful = summary.io_errors.is_empty() && summary.syntax_errors.is_empty();

    let log = SarifLog {
        schema: SARIF_SCHEMA_URI,
        version: SARIF_VERSION,
        runs: [SarifRun {
            properties: summary.comparison.as_ref(),
            tool: SarifTool {
                driver: SarifDriver {
                    name: "xpx",
                    version: env!("CARGO_PKG_VERSION"),
                    information_uri: XPX_INFORMATION_URI,
                    rules,
                    notifications,
                },
            },
            column_kind: "unicodeCodePoints",
            newline_sequences: ["\r\n", "\n", "\r"],
            invocations: [SarifInvocation {
                execution_successful,
                tool_execution_notifications,
            }],
            results,
        }],
    };

    let mut json = serde_json::to_string_pretty(&log).unwrap_or_else(|_| "{}".to_string());
    json.push('\n');
    json
}

fn format_concise(summary: &CheckSummary) -> String {
    let mut out = String::new();
    for diag in &summary.diagnostics {
        let _ = writeln!(
            out,
            "{}:{}: [{}] {}",
            diag.path.display(),
            report_location(&summary.notebooks, &diag.path, diag.location),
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
    base: TextSize,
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
                    Some(JsonLocation::from(
                        report_location(&summary.notebooks, &diag.path, start_loc).location,
                    )),
                    Some(JsonLocation::from(
                        report_location(&summary.notebooks, &diag.path, end_loc).location,
                    )),
                ),
                None => (None, None),
            };
            JsonEdit {
                start: (edit.start() - base).to_u32(),
                end: (edit.end() - base).to_u32(),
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

pub(crate) fn json_items(summary: &CheckSummary) -> (Vec<JsonItem<'_>>, usize) {
    let CheckSummary {
        diagnostics,
        syntax_errors,
        io_errors,
        fix_warnings,
        notebooks,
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
            cell: None,
            cell_id: None,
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
        let shown = report_location(notebooks, &err.path, err.location);
        items.push(JsonItem {
            kind: "syntax-error",
            rule: None,
            pack: None,
            severity: Severity::Error,
            path: err.path.display().to_string(),
            cell: shown.cell.map(OneIndexed::get),
            cell_id: shown.cell_id,
            line: Some(shown.location.line.get()),
            column: Some(shown.location.column.get()),
            start: None,
            end: None,
            message: &err.message,
            fixable: false,
            fix: None,
            evidence: Vec::new(),
        });
    }

    for warning in fix_warnings {
        let cell = warning.cell_location(notebooks);
        items.push(JsonItem {
            kind: "fix-warning",
            rule: warning.rule,
            pack: warning
                .rule
                .and_then(|id| id.split_once('/').map(|(p, _)| p)),
            severity: Severity::Warning,
            path: warning.path.display().to_string(),
            cell: cell.and_then(|shown| shown.cell).map(OneIndexed::get),
            cell_id: cell.and_then(|shown| shown.cell_id),
            line: cell.map(|shown| shown.location.line.get()).or(warning.line),
            column: None,
            start: None,
            end: None,
            message: &warning.message,
            fixable: false,
            fix: None,
            evidence: Vec::new(),
        });
    }

    let first_diagnostic = items.len();
    for d in diagnostics {
        let shown = report_location(notebooks, &d.path, d.location);
        let base = notebooks
            .get(&d.path)
            .and_then(|map| map.cell_range(d.range.start()))
            .map_or(TextSize::new(0), TextRange::start);
        let fix = d
            .fix
            .as_ref()
            .map(|fix| build_json_fix(d, fix, summary, base, &mut line_indices));
        items.push(JsonItem {
            kind: "diagnostic",
            rule: Some(d.rule.id),
            pack: Some(d.rule.pack.as_str()),
            severity: d.severity,
            path: d.path.display().to_string(),
            cell: shown.cell.map(OneIndexed::get),
            cell_id: shown.cell_id,
            line: Some(shown.location.line.get()),
            column: Some(shown.location.column.get()),
            start: Some((d.range.start() - base).to_u32()),
            end: Some((d.range.end() - base).to_u32()),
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

    (items, first_diagnostic)
}

fn format_json(summary: &CheckSummary) -> String {
    #[derive(Serialize)]
    struct Report<'a> {
        summary: &'a Comparison,
        diagnostics: Vec<JsonItem<'a>>,
    }
    let (items, _) = json_items(summary);
    let mut json = match &summary.comparison {
        Some(summary) => serde_json::to_string_pretty(&Report {
            summary,
            diagnostics: items,
        }),
        None => serde_json::to_string_pretty(&items),
    }
    .unwrap_or_else(|_| "[]".to_string());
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

impl fmt::Display for Fact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Note(note) => f.write_str(note),
            #[cfg(feature = "typed")]
            Self::Type(evidence) => {
                f.write_str(match evidence.uncertainty {
                    TypeUncertainty::None if evidence.matched => "inferred type",
                    TypeUncertainty::None => "type did not match",
                    TypeUncertainty::Dynamic => "uncertain type (dynamic)",
                    TypeUncertainty::Unresolved => "uncertain type (unresolved)",
                    TypeUncertainty::PartialUnion => "uncertain type (partial union)",
                    TypeUncertainty::MixedUnion => "uncertain type (mixed union)",
                    TypeUncertainty::MissingProbe => "uncertain type (missing probe)",
                    TypeUncertainty::ClassObjectNotInstance => {
                        "class object instead of an instance"
                    }
                })?;
                if let Some(summary) = evidence
                    .display_summary
                    .as_deref()
                    .filter(|s| !s.is_empty())
                {
                    write!(f, " `{summary}`")?;
                } else if !evidence.matched_fqns.is_empty() {
                    f.write_str(" `")?;
                    for (i, fqn) in sorted_fqns(evidence).iter().enumerate() {
                        if i > 0 {
                            f.write_str(" | ")?;
                        }
                        write!(f, "{}.{}", fqn.module, fqn.name)?;
                    }
                    f.write_char('`')?;
                }
                if let Some(note) = evidence.note.as_deref().filter(|s| !s.is_empty()) {
                    write!(f, " — {note}")?;
                }
                Ok(())
            }
        }
    }
}

fn evidence_notes<'a>(
    diag: &'a Diagnostic,
    summary: &'a CheckSummary,
    line_indices: &mut FxHashMap<&'a PathBuf, LineIndex>,
) -> Vec<annotate_snippets::Message<'static>> {
    diag.evidence
        .iter()
        .map(|evidence| {
            let span = evidence.span(diag, summary, line_indices);
            let mut text = String::new();
            if let Some(path) = span.path {
                let _ = write!(text, "{}", path.display());
                text.push_str(if span.location.is_some() || span.cell.is_some() {
                    ":"
                } else {
                    ": "
                });
            }
            if let Some(location) = span.location {
                let shown = ReportLocation {
                    cell: span.cell.and_then(OneIndexed::new),
                    cell_id: span.cell_id,
                    location,
                };
                let _ = write!(text, "{shown}: ");
            } else if let Some(cell) = span.cell {
                let _ = write!(text, "cell {cell}: ");
            }
            let _ = write!(text, "{}", evidence.fact);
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

    for diag in &summary.diagnostics {
        let level = match diag.severity {
            Severity::Error => Level::ERROR,
            Severity::Warning => Level::WARNING,
            Severity::Info => Level::INFO,
            Severity::Hint => Level::HELP,
        };
        let title = format!("[{}] {}", diag.rule.id, diag.message);
        let start = diag.range.start().to_usize();
        let end = diag.range.end().to_usize();

        let shown = report_location(&summary.notebooks, &diag.path, diag.location);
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
            // Keep the context lines inside the notebook cell, or the whole file for scripts.
            let (first_line, last_line) = summary
                .notebooks
                .get(&diag.path)
                .and_then(|map| map.cell_range(diag.range.start()))
                .map_or((1, index.line_count()), |cell| {
                    (
                        index.line_index(cell.start()).get(),
                        index.line_index(cell.end()).get(),
                    )
                });
            let start_line = index.line_index(diag.range.start()).get();
            let end_line = index.line_index(diag.range.end()).get();
            let win_start_line = start_line.saturating_sub(2).max(first_line);
            let win_end_line = (end_line + 2).min(last_line);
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
                                .line_start(win_start_line - first_line + 1)
                                .path(&path_str)
                                .cell_index(shown.cell.map(OneIndexed::get))
                                .annotation(AnnotationKind::Primary.span(rel_start..rel_end)),
                        )
                        .elements(notes),
                ];
                if options.show_fixes
                    && let Some(fix) = &diag.fix
                    && let Some(suggestion) =
                        build_fix_suggestion_group(fix, source, index, first_line)
                {
                    groups.push(suggestion);
                }
                let _ = writeln!(out, "{}", renderer.render(&groups));
                continue;
            }
        }

        if notes.is_empty() {
            let _ = writeln!(out, "{}:{shown}: {title}", diag.path.display());
        } else {
            let origin = Origin::path(normalize_untrusted_str(&diag.path.to_string_lossy()))
                .cell_index(shown.cell.map(OneIndexed::get))
                .line(shown.location.line.get())
                .char_column(shown.location.column.get());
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
    use crate::rules::arch::reindex_is_default::RULE;
    use crate::{FileIoError, FixWarning, SyntaxDiagnostic};

    fn make_diag(fix: Fix) -> Diagnostic {
        Diagnostic {
            impact: None,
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
        let note = |start: u32, text: &str| {
            Evidence::new(
                TextRange::at(start.into(), 1.into()),
                Fact::Note(text.into()),
            )
        };
        let original = "foo\nbar";
        let index = LineIndex::from_source_text(original);
        let origin = EvidenceOrigin {
            path: "origin.py".into(),
            location: Some(index.line_column(4.into(), original)),
            end_location: Some(index.line_column(5.into(), original)),
            cell: None,
            cell_id: None,
        };
        // Rendering must ignore the post-fix contents, even when the range is still valid.
        summary
            .sources
            .insert(origin.path.clone(), "foo bar".into());
        summary.diagnostics[0].evidence = vec![
            note(11, "assignment"),
            note(4, "producer").with_origin(origin),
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
        assert_eq!(evidence[1]["path"], "origin.py");
        assert_eq!(evidence[1]["location"], json!({"line": 2, "column": 1}));
        assert_eq!(evidence[1]["end_location"], json!({"line": 2, "column": 2}));
        assert_eq!(evidence[2], json!({"kind": "note", "note": "inside UTF-8"}));
        assert_eq!(evidence[3], json!({"kind": "note", "note": "past EOF"}));
        let pretty = format_diagnostics(&summary, OutputFormat::Pretty, true);
        assert!(pretty.contains('\x1b'));
        assert!(pretty.contains("2:5: assignment"), "{pretty}");
        assert!(pretty.contains("origin.py:2:1: producer"), "{pretty}");

        summary.sources.clear();
        let fallback = format_pretty(&summary, FormatOptions::default());
        assert!(fallback.contains("test.py:1:1"), "{fallback}");
        assert!(fallback.contains("origin.py:2:1: producer"), "{fallback}");
    }

    #[test]
    fn notebook_origin_is_self_contained_and_pretty_notes_stay_on_one_line() {
        let mut summary = evidence_summary();
        let diag = &mut summary.diagnostics[0];
        let origin = EvidenceOrigin {
            path: "input.ipynb".into(),
            location: Some(diag.location),
            end_location: None,
            cell: Some(3),
            cell_id: Some("data".into()),
        };
        diag.evidence
            .push(Evidence::new(diag.range, Fact::Note("a\nb\rc".into())).with_origin(origin));
        let json: serde_json::Value = serde_json::from_str(&format_json(&summary)).expect("JSON");
        assert_eq!(
            json[0]["evidence"][0],
            serde_json::json!({
                "kind": "note", "note": "a\nb\rc", "path": "input.ipynb", "cell": 3,
                "cell_id": "data", "start": 0, "end": 1, "location": {"line": 1, "column": 1}
            })
        );
        let pretty = format_pretty(&summary, FormatOptions::default());
        assert!(pretty.contains("input.ipynb:cell 3:1:1: a b c"), "{pretty}");
    }

    #[cfg(feature = "typed")]
    #[test]
    fn typed_evidence_keeps_uncertainty_and_orders_qualified_names() {
        use serde_json::json;

        let mut summary = evidence_summary();
        let diag = &mut summary.diagnostics[0];
        let fqns = ["polars", "pandas", "polars"].map(|module| NominalClassFqn {
            module: module.into(),
            name: "DataFrame".into(),
        });
        let evidence = TypeEvidence::unmatched(
            TypeUncertainty::PartialUnion,
            fqns.into(),
            Some(String::new()),
            Some(String::new()),
        );
        let fact = Fact::Type(evidence);
        assert_eq!(
            fact.to_string(),
            "uncertain type (partial union) `pandas.DataFrame | polars.DataFrame`"
        );
        diag.evidence.push(Evidence::new(diag.range, fact));
        let items: serde_json::Value = serde_json::from_str(&format_json(&summary)).expect("JSON");
        assert_eq!(
            items[0]["evidence"][0],
            json!({
                "kind": "type", "matched": false, "uncertainty": "partial_union",
                "start": 0, "end": 1, "location": {"line": 1, "column": 1},
                "end_location": {"line": 1, "column": 2},
                "matched_fqns": [{"module": "pandas", "name": "DataFrame"},
                                 {"module": "polars", "name": "DataFrame"}]
            })
        );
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
    fn github_format_escapes_properties_messages_unicode_and_multiline_spans() {
        use crate::rules::pandas::apply_pd_series::RULE as PANDAS_RULE;
        use crate::rules::pymc::removed_sd_parameter::RULE as PYMC_RULE;
        use crate::rules::python::import_alias::RULE as PYTHON_RULE;

        let clean = CheckSummary::default();
        assert_eq!(format_diagnostics(&clean, OutputFormat::Github, false), "");

        let special_path = PathBuf::from("/proj/dir,1:2/café%0A.py");
        let source = "x = \"café\" + foo(a)\nbar(\n    1,\n    2,\n)\n";
        let foo_start = source.find("foo(a)").expect("foo");
        let foo_end = foo_start + "foo(a)".len();
        let bar_start = source.find("bar(").expect("bar");
        let bar_end = source.rfind(")\n").expect("rparen") + 1;
        let idx = LineIndex::from_source_text(source);

        let mut summary = CheckSummary::default();
        summary
            .sources
            .insert(special_path.clone(), source.to_string());
        summary.io_errors.push(FileIoError {
            path: PathBuf::from("/proj/a,b:c%d.py"),
            message: "bad\r\nread 100%".to_string(),
        });
        summary.syntax_errors.push(SyntaxDiagnostic {
            path: PathBuf::from("-"),
            location: LineColumn {
                line: OneIndexed::from_zero_indexed(1),
                column: OneIndexed::from_zero_indexed(3),
            },
            message: "unexpected\ntoken".to_string(),
        });
        summary.fix_warnings.push(FixWarning {
            path: PathBuf::from("/proj/warn.py"),
            rule: Some(RULE.id),
            line: Some(5),
            message: "skipped 50%".to_string(),
        });
        // Single-line Unicode span (`x = "café" + ` is 13 Unicode chars, so `foo(a)` is cols 14..20).
        summary.diagnostics.push(Diagnostic {
            impact: None,
            evidence: Vec::new(),
            rule: &PYMC_RULE,
            severity: Severity::Error,
            path: special_path.clone(),
            range: TextRange::new(
                TextSize::try_from(foo_start).expect("u32"),
                TextSize::try_from(foo_end).expect("u32"),
            ),
            location: idx.line_column(TextSize::try_from(foo_start).expect("u32"), source),
            message: "100% bad\r\nline2".to_string(),
            fix: None,
        });
        // Multi-line span (lines 2..5) must omit `col` and `endColumn` per GitHub Actions spec.
        summary.diagnostics.push(Diagnostic {
            impact: None,
            evidence: Vec::new(),
            rule: &PANDAS_RULE,
            severity: Severity::Warning,
            path: special_path,
            range: TextRange::new(
                TextSize::try_from(bar_start).expect("u32"),
                TextSize::try_from(bar_end).expect("u32"),
            ),
            location: idx.line_column(TextSize::try_from(bar_start).expect("u32"), source),
            message: "multiline span".to_string(),
            fix: None,
        });
        // Relative path without captured source resolves `file=` to absolute path while keeping
        // the short path in the message body and mapping Info to `notice`.
        summary.diagnostics.push(Diagnostic {
            impact: None,
            evidence: Vec::new(),
            rule: &PYTHON_RULE,
            severity: Severity::Info,
            path: PathBuf::from("./no_source.py"),
            range: TextRange::new(TextSize::from(0), TextSize::from(5)),
            location: LineColumn {
                line: OneIndexed::MIN,
                column: OneIndexed::from_zero_indexed(2),
            },
            message: "info notice".to_string(),
            fix: None,
        });

        let expected_abs_rel = std::path::absolute("./no_source.py").expect("absolute path");
        let rendered = format_diagnostics(&summary, OutputFormat::Github, false);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 6, "{rendered}");
        assert_eq!(
            lines[0],
            "::error file=/proj/a%2Cb%3Ac%25d.py,title=xpx (io-error)::/proj/a,b:c%25d.py: io error: bad%0D%0Aread 100%25"
        );
        assert_eq!(
            lines[1],
            "::error file=-,line=2,col=4,title=xpx (syntax-error)::-:2:4: syntax error: unexpected%0Atoken"
        );
        assert_eq!(
            lines[2],
            "::warning file=/proj/warn.py,line=5,title=xpx (arch/reindex-is-default)::/proj/warn.py:5: [arch/reindex-is-default] skipped 50%25"
        );
        assert_eq!(
            lines[3],
            "::error file=/proj/dir%2C1%3A2/café%250A.py,line=1,col=14,endLine=1,endColumn=20,title=xpx (pymc/removed-sd-parameter)::/proj/dir,1:2/café%250A.py:1:14: [pymc/removed-sd-parameter] 100%25 bad%0D%0Aline2"
        );
        assert_eq!(
            lines[4],
            "::warning file=/proj/dir%2C1%3A2/café%250A.py,line=2,endLine=5,title=xpx (pandas/apply-pd-series)::/proj/dir,1:2/café%250A.py:2:1: [pandas/apply-pd-series] multiline span"
        );
        assert_eq!(
            lines[5],
            format!(
                "::notice file={},line=1,col=3,title=xpx (python/import-alias)::./no_source.py:1:3: [python/import-alias] info notice",
                expected_abs_rel.display()
            )
        );
    }

    #[test]
    fn statistics_track_mixed_fixability_and_handle_empty_summary() {
        use crate::rules::pandas::apply_pd_series::RULE as PANDAS_RULE;

        let empty = CheckSummary::default();
        assert_eq!(format_statistics(&empty, OutputFormat::Pretty), "");
        assert_eq!(format_statistics(&empty, OutputFormat::Json).trim(), "[]");

        let make = |rule: &'static RuleMeta, fixable: bool| Diagnostic {
            impact: None,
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
            impact: None,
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
            impact: None,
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
            impact: None,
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
            },
        );
        assert!(rendered.contains("c = 3"), "{rendered}");
        assert!(rendered.contains("- b = 2"), "{rendered}");
    }

    #[test]
    fn format_diffs_handles_stray_cr_terminal_cr_and_quotes_ambiguous_paths() {
        let diffs = vec![
            FileDiff {
                path: PathBuf::from("bad\nname.py"),
                original: "import typing as typing\nx = \"a\rb\"\n".to_string(),
                fixed: "import typing\nx = \"a\rb\"\n".to_string(),
            },
            FileDiff {
                path: PathBuf::from("\"quoted\".py"),
                original: "import typing as typing\r".to_string(),
                fixed: "import typing\r".to_string(),
            },
        ];
        let rendered = format_diffs(&diffs);
        assert!(
            rendered.starts_with("--- \"bad\\nname.py\"\n+++ \"bad\\nname.py\"\n"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains("-import typing as typing\n+import typing\n x = \"a\rb\"\n"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains("--- \"\\\"quoted\\\".py\"\n+++ \"\\\"quoted\\\".py\"\n"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains(
                "-import typing as typing\r\n\\ No newline at end of file\n+import typing\r\n\\ No newline at end of file\n"
            ),
            "{rendered:?}"
        );
    }
}
