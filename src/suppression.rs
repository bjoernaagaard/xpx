use std::path::Path;
use std::sync::LazyLock;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::{TokenKind, Tokens};
use ruff_python_index::Indexer;
use ruff_source_file::{LineIndex, OneIndexed, SourceCode};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::FxHashMap;

use crate::config::Config;
use crate::diagnostic::Diagnostic;
use crate::registry::{FixSafety, META_RULES, Pack, RuleMeta, RuleSet, Severity, all_rules};
use crate::rules::python::canonical_api;

pub static UNUSED_SUPPRESSION_RULE: RuleMeta = RuleMeta {
    id: "xpx/unused-suppression",
    name: "unused-suppression",
    pack: Pack::Xpx,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Remove unused inline `# xpx: ignore[...]` suppression.",
};

pub static INVALID_SUPPRESSION_RULE: RuleMeta = RuleMeta {
    id: "xpx/invalid-suppression",
    name: "invalid-suppression",
    pack: Pack::Xpx,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Fix malformed or unknown rule ID in `# xpx: ignore[...]`.",
};

struct RuleLookup {
    by_id: FxHashMap<&'static str, &'static RuleMeta>,
    by_name: FxHashMap<&'static str, Vec<&'static RuleMeta>>,
}

static RULE_LOOKUP: LazyLock<RuleLookup> = LazyLock::new(|| {
    let mut by_id = FxHashMap::default();
    let mut by_name: FxHashMap<&'static str, Vec<&'static RuleMeta>> = FxHashMap::default();
    for &rule in all_rules() {
        by_id.insert(rule.id, rule);
        by_name.entry(rule.name).or_default().push(rule);
    }
    for rules in by_name.values_mut() {
        rules.sort_by_key(|r| r.id);
    }
    RuleLookup { by_id, by_name }
});

enum ResolvedRule {
    Exact(&'static RuleMeta),
    Ambiguous(Vec<&'static str>),
    PackOnly(&'static str),
    MetaRule(&'static str),
    Unknown,
}

fn resolve_rule_id(raw: &str, config: &Config) -> ResolvedRule {
    if raw.starts_with("policy/")
        && let Some(rule) = config.policy_rule(raw)
    {
        return ResolvedRule::Exact(rule);
    }
    let lookup = &*RULE_LOOKUP;
    if let Some(&rule) = lookup.by_id.get(raw) {
        return ResolvedRule::Exact(rule);
    }
    if let Some(matches) = lookup.by_name.get(raw) {
        return match matches.as_slice() {
            [only] => ResolvedRule::Exact(only),
            many => ResolvedRule::Ambiguous(many.iter().map(|r| r.id).collect()),
        };
    }
    if let Some(&meta) = META_RULES
        .iter()
        .find(|rule| rule.id == raw || rule.name == raw)
    {
        return ResolvedRule::MetaRule(meta.id);
    }
    if let Some(pack) = Pack::ALL.iter().find(|p| p.as_str() == raw) {
        return ResolvedRule::PackOnly(pack.as_str());
    }
    ResolvedRule::Unknown
}

#[derive(Debug)]
struct SuppressionEntry {
    line: usize,
    range: TextRange,
    target_rule: &'static RuleMeta,
    used: bool,
}

#[derive(Debug)]
struct InvalidSuppression {
    range: TextRange,
    message: String,
}

#[derive(Debug)]
struct ParsedSuppressions<'a> {
    config: &'a Config,
    entries: Vec<SuppressionEntry>,
    by_line: FxHashMap<usize, Vec<usize>>,
    invalid: Vec<InvalidSuppression>,
}

enum Insertion {
    Extend(TextSize),
    Append(TextSize),
}

/// Syntax shared by all ignore actions for one version of a document.
pub struct IgnoreEdits {
    index: Indexer,
    jumps: Vec<(usize, usize)>,
}

impl IgnoreEdits {
    pub fn new(source: &str, tokens: &Tokens, locator: &LineIndex) -> Self {
        let index = Indexer::from_tokens(tokens, source);
        let jumps = build_line_jump_intervals(tokens, &index, locator);
        Self { index, jumps }
    }

    /// Follow the same physical lines as suppression matching. A leading BOM
    /// does not change the line number of a backslash continuation.
    pub fn edit(
        &self,
        source: &SourceCode<'_, '_>,
        config: &Config,
        finding: &Diagnostic,
    ) -> Option<Edit> {
        let start = source.line_index(finding.range.start()).get();
        let target = OneIndexed::new(resolve_line(start, &self.jumps))?;
        if target.get() > source.line_count() {
            return None;
        }
        let line = TextRange::new(source.line_start(target), source.line_end_exclusive(target));
        let rule_id = finding.rule.id;
        let insertion = self
            .index
            .comment_ranges()
            .comments_in_range(line)
            .last()
            .and_then(|comment| {
                let text = source.slice(*comment);
                if !text.contains("xpx:") {
                    return None;
                }
                ParsedSuppressions::new(config).parse_comment_token(
                    text,
                    comment.start(),
                    target.get(),
                )
            });
        Some(match insertion.unwrap_or(Insertion::Append(line.end())) {
            Insertion::Extend(at) => Edit::insertion(format!(", {rule_id}"), at),
            Insertion::Append(at) => Edit::insertion(format!("  # xpx: ignore[{rule_id}]"), at),
        })
    }
}

impl<'a> ParsedSuppressions<'a> {
    fn new(config: &'a Config) -> Self {
        Self {
            config,
            entries: Vec::new(),
            by_line: FxHashMap::default(),
            invalid: Vec::new(),
        }
    }

    fn from_tokens(source: &str, tokens: &Tokens, locator: &LineIndex, config: &'a Config) -> Self {
        let mut parsed = Self::new(config);
        for token in tokens {
            if token.kind().is_comment() {
                let text = &source[token.range()];
                if !text.contains("xpx:") {
                    continue;
                }
                let line = locator.line_index(token.start()).get();
                parsed.parse_comment_token(text, token.start(), line);
            }
        }
        parsed
    }

    fn parse_comment_token(
        &mut self,
        text: &str,
        token_start: TextSize,
        line: usize,
    ) -> Option<Insertion> {
        let mut insertion = None;
        let bytes = text.as_bytes();
        let mut cursor = 0usize;
        while cursor < bytes.len() {
            let Some(rel_hash) = text[cursor..].find('#') else {
                break;
            };
            let hash_pos = cursor + rel_hash;
            let after_hash = skip_hspaces(text, hash_pos + 1);
            let Some(rest_after_xpx) = text[after_hash..].strip_prefix("xpx:") else {
                cursor = hash_pos + 1;
                continue;
            };
            let after_xpx = text.len() - rest_after_xpx.len();
            let kw_start = skip_hspaces(text, after_xpx);
            let segment_end = text[kw_start..]
                .find('#')
                .map_or(text.len(), |i| kw_start + i);
            let Some(after_kw_str) = text[kw_start..segment_end].strip_prefix("ignore") else {
                let trimmed_end = text[..segment_end].trim_end().len();
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, hash_pos, trimmed_end.max(after_xpx)),
                    message: "Unknown `# xpx:` directive; expected `# xpx: ignore[<pack>/<rule>]`."
                        .to_string(),
                });
                cursor = segment_end;
                continue;
            };
            let after_kw = segment_end - after_kw_str.len();
            if after_kw_str
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                let trimmed_end = text[..segment_end].trim_end().len();
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, hash_pos, trimmed_end.max(after_kw)),
                    message: "Unknown `# xpx:` directive; expected `# xpx: ignore[<pack>/<rule>]`."
                        .to_string(),
                });
                cursor = segment_end;
                continue;
            }

            let bracket_pos = skip_hspaces(text, after_kw);
            if bracket_pos >= segment_end || !text[bracket_pos..].starts_with('[') {
                let trimmed_end = text[..segment_end].trim_end().len();
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, hash_pos, trimmed_end.max(after_kw)),
                    message:
                        "Malformed `# xpx: ignore` directive; expected `# xpx: ignore[<pack>/<rule>]`."
                            .to_string(),
                });
                cursor = segment_end;
                continue;
            }

            let inner_start = bracket_pos + 1;
            let Some(rel_close) = text[inner_start..segment_end].find(']') else {
                let trimmed_end = text[..segment_end].trim_end().len();
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, hash_pos, trimmed_end.max(inner_start)),
                    message: "Unclosed `[` in `# xpx: ignore[...]` directive.".to_string(),
                });
                cursor = segment_end;
                continue;
            };
            let close_pos = inner_start + rel_close;
            let after_close = close_pos + 1;

            if let Some(next_ch) = text[after_close..].chars().next()
                && !matches!(next_ch, ' ' | '\t' | '#')
            {
                let bad_end = text[after_close..]
                    .find([' ', '\t', '#'])
                    .map_or(text.len(), |i| after_close + i);
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, after_close, bad_end),
                    message: "Unexpected trailing characters after `]` in `# xpx: ignore[...]`."
                        .to_string(),
                });
                cursor = bad_end;
                continue;
            }

            let errors = self.invalid.len();
            self.parse_rule_list(text, token_start, inner_start, close_pos, line);
            if self.invalid.len() == errors {
                insertion = self
                    .entries
                    .last()
                    .map(|entry| Insertion::Extend(entry.range.end()));
            }

            let trailing_start = skip_hspaces(text, after_close);
            if text[trailing_start..].starts_with('#') {
                cursor = trailing_start;
            } else {
                // A trailing explanation owns the rest of the comment. Insert
                // before it even when the preceding list was malformed.
                if insertion.is_none() && trailing_start < text.len() {
                    insertion = Some(Insertion::Append(
                        sub_range(token_start, close_pos, after_close).end(),
                    ));
                }
                break;
            }
        }
        insertion
    }

    fn parse_rule_list(
        &mut self,
        text: &str,
        token_start: TextSize,
        inner_start: usize,
        close_pos: usize,
        line: usize,
    ) {
        let inner = &text[inner_start..close_pos];
        if inner.trim().is_empty() {
            self.invalid.push(InvalidSuppression {
                range: sub_range(token_start, inner_start - 1, close_pos + 1),
                message: "Empty rule list in `# xpx: ignore[]`; specify at least one rule ID."
                    .to_string(),
            });
            return;
        }

        let mut seg_start = inner_start;
        for part in inner.split(',') {
            let seg_end = seg_start + part.len();
            let trimmed_start = skip_hspaces(text, seg_start).min(seg_end);
            let trimmed = text[trimmed_start..seg_end].trim_end();
            let trimmed_end = trimmed_start + trimmed.len();
            if trimmed.is_empty() {
                let end = if seg_start < seg_end {
                    seg_end
                } else {
                    (seg_start + 1).min(close_pos + 1)
                };
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, seg_start.min(close_pos), end),
                    message: "Empty rule ID in `# xpx: ignore[...]`.".to_string(),
                });
            } else {
                let range = sub_range(token_start, trimmed_start, trimmed_end);
                self.record_rule_token(trimmed, range, line);
            }
            seg_start = seg_end + 1;
        }
    }

    fn record_rule_token(&mut self, token: &str, range: TextRange, line: usize) {
        match resolve_rule_id(token, self.config) {
            ResolvedRule::Exact(rule) => {
                let idx = self.entries.len();
                self.entries.push(SuppressionEntry {
                    line,
                    range,
                    target_rule: rule,
                    used: false,
                });
                self.by_line.entry(line).or_default().push(idx);
            }
            ResolvedRule::Ambiguous(candidates) => {
                self.invalid.push(InvalidSuppression {
                    range,
                    message: format!(
                        "Ambiguous rule name `{token}` in `# xpx: ignore[...]`; use a full `<pack>/<rule>` ID (matches: {}).",
                        candidates.join(", ")
                    ),
                });
            }
            ResolvedRule::PackOnly(pack) => {
                self.invalid.push(InvalidSuppression {
                    range,
                    message: format!(
                        "`{pack}` is a pack name, not a rule ID; specify a specific `<pack>/<rule>` ID in `# xpx: ignore[...]`."
                    ),
                });
            }
            ResolvedRule::MetaRule(id) => {
                self.invalid.push(InvalidSuppression {
                    range,
                    message: format!(
                        "`{id}` cannot be suppressed inline; use `ignore` or `per-file-ignores` in configuration."
                    ),
                });
            }
            ResolvedRule::Unknown => {
                self.invalid.push(InvalidSuppression {
                    range,
                    message: format!(
                        "Unknown rule ID `{token}` in `# xpx: ignore[...]`; use `xpx rules` to list valid rule IDs."
                    ),
                });
            }
        }
    }

    fn suppress_diagnostic(&mut self, candidate_lines: &[usize], rule_id: &'static str) -> bool {
        for &line in candidate_lines {
            let Some(indices) = self.by_line.get(&line) else {
                continue;
            };
            for &idx in indices {
                if self.entries[idx].target_rule.id == rule_id {
                    self.entries[idx].used = true;
                    return true;
                }
            }
        }
        false
    }

    fn emit_meta_diagnostics(self, ctx: &MetaEmitContext<'_>, out: &mut Vec<Diagnostic>) {
        if ctx.rule_set.is_meta_rule_enabled(&INVALID_SUPPRESSION_RULE) {
            let severity = ctx
                .config
                .effective_severity(&INVALID_SUPPRESSION_RULE, INVALID_SUPPRESSION_RULE.severity);
            for item in self.invalid {
                let location = ctx.locator.line_column(item.range.start(), ctx.source);
                let mut diagnostic = Diagnostic::new(
                    &INVALID_SUPPRESSION_RULE,
                    ctx.path,
                    item.range,
                    location,
                    item.message,
                );
                diagnostic.severity = severity;
                out.push(diagnostic);
            }
        }

        if ctx.rule_set.is_meta_rule_enabled(&UNUSED_SUPPRESSION_RULE) {
            let severity = ctx
                .config
                .effective_severity(&UNUSED_SUPPRESSION_RULE, UNUSED_SUPPRESSION_RULE.severity);
            for entry in self.entries {
                if entry.used
                    || !ctx.rule_set.is_enabled(entry.target_rule)
                    || !is_rule_active_for_config(entry.target_rule, ctx)
                {
                    continue;
                }
                let location = ctx.locator.line_column(entry.range.start(), ctx.source);
                let mut diagnostic = Diagnostic::new(
                    &UNUSED_SUPPRESSION_RULE,
                    ctx.path,
                    entry.range,
                    location,
                    format!(
                        "Unused `# xpx: ignore[{}]` suppression on line {}.",
                        entry.target_rule.id, entry.line
                    ),
                );
                diagnostic.severity = severity;
                out.push(diagnostic);
            }
        }
    }
}

fn is_rule_active_for_config(rule: &RuleMeta, ctx: &MetaEmitContext<'_>) -> bool {
    if rule.pack == Pack::Policy || rule.id == "python/canonical-api" {
        return ctx
            .config
            .policies
            .as_ref()
            .is_some_and(|p| p.active_for_path(ctx.config, ctx.path, rule, ctx.rule_set));
    }
    match rule.id {
        "python/citation-outside-references" => ctx.config.matches_citation_path(ctx.path),
        "python/source-derived-name" => ctx.source_derived_name_active,
        _ => true,
    }
}

pub(crate) struct MetaEmitContext<'a> {
    pub source: &'a str,
    pub path: &'a Path,
    pub locator: &'a LineIndex,
    pub rule_set: &'a RuleSet,
    pub config: &'a Config,
    pub source_derived_name_active: bool,
}

pub(crate) struct SuppressionContext<'a> {
    pub meta: MetaEmitContext<'a>,
    pub tokens: &'a Tokens,
    pub indexer: &'a Indexer,
}

/// Filter suppressed diagnostics in place and append any `xpx/invalid-suppression` or
/// `xpx/unused-suppression` diagnostics.
pub(crate) fn apply_suppressions(
    ctx: &SuppressionContext<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    canonical: &mut Vec<canonical_api::Hit<'_>>,
) {
    let mut parsed = ParsedSuppressions::from_tokens(
        ctx.meta.source,
        ctx.tokens,
        ctx.meta.locator,
        ctx.meta.config,
    );
    if parsed.entries.is_empty() && parsed.invalid.is_empty() {
        return;
    }

    let jump_intervals = build_line_jump_intervals(ctx.tokens, ctx.indexer, ctx.meta.locator);
    let mut candidates = Vec::with_capacity(4);

    let mut visible = |range, rule| {
        collect_candidate_lines(range, ctx.meta.locator, &jump_intervals, &mut candidates);
        !parsed.suppress_diagnostic(&candidates, rule)
    };
    diagnostics.retain(|diag| visible(diag.range, diag.rule.id));
    canonical.retain(|hit| visible(hit.range(), canonical_api::RULE.id));

    parsed.emit_meta_diagnostics(&ctx.meta, diagnostics);
}

/// Validate `# xpx: ignore[...]` directives in a file where no regular packs activated.
pub(crate) fn check_suppressions_only(
    source: &str,
    tokens: &Tokens,
    path: &Path,
    rule_set: &RuleSet,
    config: &Config,
) -> Vec<Diagnostic> {
    if !rule_set.is_meta_rule_enabled(&INVALID_SUPPRESSION_RULE)
        && !rule_set.is_meta_rule_enabled(&UNUSED_SUPPRESSION_RULE)
    {
        return Vec::new();
    }
    let locator = LineIndex::from_source_text(source);
    let parsed = ParsedSuppressions::from_tokens(source, tokens, &locator, config);
    let mut diagnostics = Vec::new();
    let meta = MetaEmitContext {
        source,
        path,
        locator: &locator,
        rule_set,
        config,
        source_derived_name_active: false,
    };
    parsed.emit_meta_diagnostics(&meta, &mut diagnostics);
    diagnostics
}

fn build_line_jump_intervals(
    tokens: &Tokens,
    indexer: &Indexer,
    locator: &LineIndex,
) -> Vec<(usize, usize)> {
    let mut intervals = Vec::new();
    let strings = tokens
        .iter()
        .filter(|token| token.kind() == TokenKind::String)
        .map(Ranged::range);
    for range in strings.chain(indexer.interpolated_string_ranges().values().copied()) {
        let start_line = locator.line_index(range.start()).get();
        let end_offset = if range.is_empty() {
            range.start()
        } else {
            (range.end() - TextSize::from(1)).max(range.start())
        };
        let end_line = locator.line_index(end_offset).get();
        if end_line > start_line {
            intervals.push((start_line, end_line));
        }
    }
    for &offset in indexer.continuation_line_starts() {
        let line = locator.line_index(offset).get();
        intervals.push((line, line.saturating_add(1)));
    }
    if intervals.is_empty() {
        return intervals;
    }
    intervals.sort_unstable();
    // Merge overlapping and touching `[start, end)` intervals so any line inside a merged interval
    // resolves directly to its final destination `end` in O(log K).
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn resolve_line(line: usize, jump_intervals: &[(usize, usize)]) -> usize {
    let idx = jump_intervals.partition_point(|&(start, _)| start <= line);
    if idx > 0 {
        let (_, end) = jump_intervals[idx - 1];
        if line < end {
            return end;
        }
    }
    line
}

fn push_unique_line(out: &mut Vec<usize>, line: usize) {
    if !out.contains(&line) {
        out.push(line);
    }
}

fn collect_candidate_lines(
    range: TextRange,
    locator: &LineIndex,
    jump_intervals: &[(usize, usize)],
    out: &mut Vec<usize>,
) {
    out.clear();
    let start_line = locator.line_index(range.start()).get();
    push_unique_line(out, start_line);
    push_unique_line(out, resolve_line(start_line, jump_intervals));

    let end_offset = if range.is_empty() {
        range.start()
    } else {
        (range.end() - TextSize::from(1)).max(range.start())
    };
    let end_line = locator.line_index(end_offset).get();
    push_unique_line(out, end_line);
    push_unique_line(out, resolve_line(end_line, jump_intervals));
}

fn skip_hspaces(text: &str, mut pos: usize) -> usize {
    let bytes = text.as_bytes();
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

fn sub_range(base: TextSize, start: usize, end: usize) -> TextRange {
    let start_off = TextSize::try_from(start).unwrap_or(TextSize::from(0));
    let end_off = TextSize::try_from(end).unwrap_or(start_off);
    TextRange::new(base + start_off, base + end_off.max(start_off))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::Config;
    use crate::registry::{RuleSet, Severity};

    #[test]
    fn suppresses_matching_rule_with_full_id_bare_id_and_trailing_reason() {
        let src = "\
import pandas as pd
import typing as typing  # xpx: ignore[python/import-alias] -- intentional re-export

def f(df):
    a = df['x'].apply(pd.Series)  # xpx: ignore[pandas/apply-pd-series] # legacy
    b = df['y'].apply(pd.Series)  # xpx: ignore[apply-pd-series] -- unambiguous bare name
    return a, b
";
        let rules = RuleSet::from_selectors(
            &[
                "python/import-alias".to_string(),
                "pandas/apply-pd-series".to_string(),
            ],
            &[],
        )
        .expect("valid selectors");
        let res = crate::check_source(src, Path::new("ok.py"), &rules);
        assert!(res.syntax_error.is_none());
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
    }

    #[test]
    fn supports_multiple_ids_and_coexistence_with_type_ignore_and_noqa() {
        let src = "\
import pandas as pd
import typing as typing  # noqa: PLC0414  # xpx: ignore[python/import-alias]

def f(df):
    a = df['x'].apply(pd.Series)  # type: ignore[arg-type]  # xpx: ignore[pandas/apply-pd-series] -- ok
    b = df['y'].apply(pd.Series); hasattr(a, 'foo')  # xpx: ignore[pandas/apply-pd-series, python/hasattr-probe]
    return a, b
";
        let rules = RuleSet::from_selectors(
            &[
                "python/import-alias".to_string(),
                "pandas/apply-pd-series".to_string(),
                "python/hasattr-probe".to_string(),
            ],
            &[],
        )
        .expect("valid selectors");
        let res = crate::check_source(src, Path::new("coexist.py"), &rules);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
    }

    #[test]
    fn ignores_directives_inside_string_literals_and_prose_comments() {
        let src = "\
import typing as typing
msg = \"# xpx: ignore[python/import-alias] # xpx: ignore[bad/rule]\"
# Note: you can write xpx: ignore[bad/rule] in comments
";
        let rules =
            RuleSet::from_selectors(&["python/import-alias".to_string()], &[]).expect("valid");
        let res = crate::check_source(src, Path::new("strings.py"), &rules);
        assert_eq!(res.diagnostics.len(), 1, "{:?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].rule.id, "python/import-alias");
    }

    #[test]
    fn reports_unused_duplicate_unknown_ambiguous_pack_meta_and_malformed_suppressions() {
        let src = "\
import typing as typing  # xpx: ignore[python/import-alias, python/import-alias]
x = 1  # xpx: ignore[python/import-alias]
y = 2  # xpx: ignore[no-such-pack/no-such-rule]
z = 3  # xpx: ignore[early-stop-on-test]
p = 4  # xpx: ignore[pandas]
a = 5  # xpx: ignore[]
b = 6  # xpx: ignore
c = 7  # xpx: ignore[python/import-alias
d = 8  # xpx: ignore[python/import-alias]extra
e = 9  # xpx: ingore[python/import-alias]
f = 10  # xpx: ignore[xpx/unused-suppression]
";
        let rules =
            RuleSet::from_selectors(&["python/import-alias".to_string()], &[]).expect("valid");
        let res = crate::check_source(src, Path::new("errs.py"), &rules);
        let summary: Vec<(usize, &str, &str)> = res
            .diagnostics
            .iter()
            .map(|d| (d.location.line.get(), d.rule.id, d.message.as_str()))
            .collect();
        // Line 1: first entry suppresses `python/import-alias`, second duplicate is unused.
        assert!(
            summary
                .iter()
                .any(|(l, id, _)| *l == 1 && *id == "xpx/unused-suppression"),
            "{summary:?}"
        );
        assert!(
            !summary
                .iter()
                .any(|(_, id, _)| *id == "python/import-alias"),
            "{summary:?}"
        );
        // Line 2: unused suppression on clean line.
        assert!(
            summary
                .iter()
                .any(|(l, id, _)| *l == 2 && *id == "xpx/unused-suppression"),
            "{summary:?}"
        );
        // Line 3: unknown rule ID.
        assert!(
            summary.iter().any(|(l, id, msg)| *l == 3
                && *id == "xpx/invalid-suppression"
                && msg.contains("Unknown rule ID")),
            "{summary:?}"
        );
        // Line 4: ambiguous bare rule name.
        assert!(
            summary.iter().any(|(l, id, msg)| *l == 4
                && *id == "xpx/invalid-suppression"
                && msg.contains("Ambiguous")),
            "{summary:?}"
        );
        // Line 5: pack name instead of rule ID.
        assert!(
            summary.iter().any(|(l, id, msg)| *l == 5
                && *id == "xpx/invalid-suppression"
                && msg.contains("pack name")),
            "{summary:?}"
        );
        // Lines 6-10: malformed or misspelled directives.
        for line in 6..=10 {
            assert!(
                summary
                    .iter()
                    .any(|(l, id, _)| *l == line && *id == "xpx/invalid-suppression"),
                "expected invalid-suppression on line {line}: {summary:?}"
            );
        }
        // Line 11: meta rule cannot be suppressed inline.
        assert!(
            summary.iter().any(|(l, id, msg)| *l == 11
                && *id == "xpx/invalid-suppression"
                && msg.contains("cannot be suppressed inline")),
            "{summary:?}"
        );
    }

    #[test]
    fn malformed_directive_does_not_swallow_following_valid_directive() {
        let src =
            "import typing as typing  # xpx: ignore[broken  # xpx: ignore[python/import-alias]\n";
        let rules =
            RuleSet::from_selectors(&["python/import-alias".to_string()], &[]).expect("valid");
        let res = crate::check_source(src, Path::new("recover.py"), &rules);
        assert_eq!(res.diagnostics.len(), 1, "{:?}", res.diagnostics);
        assert_eq!(res.diagnostics[0].rule.id, "xpx/invalid-suppression");
    }

    #[test]
    fn disabled_or_unconfigured_rule_suppression_is_not_reported_unused_but_inactive_pack_is() {
        // `python/import-alias` is NOT enabled when selecting only `pandas/apply-pd-series`.
        let src = "x = 1  # xpx: ignore[python/import-alias]\n";
        let rules =
            RuleSet::from_selectors(&["pandas/apply-pd-series".to_string()], &[]).expect("valid");
        let res = crate::check_source(src, Path::new("disabled.py"), &rules);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);

        // `pandas/apply-pd-series` IS enabled, even though `pandas` is not imported -> unused!
        let src2 = "x = 1  # xpx: ignore[pandas/apply-pd-series]\n";
        let res2 = crate::check_source(src2, Path::new("no_import.py"), &rules);
        assert_eq!(res2.diagnostics.len(), 1, "{:?}", res2.diagnostics);
        assert_eq!(res2.diagnostics[0].rule.id, "xpx/unused-suppression");

        // Config-gated rules stay silent on `--no-config`, so suppressions for them are not unused.
        let src3 = "\"\"\"Smith (2020).\"\"\"  # xpx: ignore[python/citation-outside-references]\ndef webel():  # xpx: ignore[python/source-derived-name]\n    pass\n";
        let res3 = crate::check_source(src3, Path::new("unconfigured.py"), &RuleSet::default());
        assert!(
            !res3
                .diagnostics
                .iter()
                .any(|d| d.rule.id == "xpx/unused-suppression"),
            "{:?}",
            res3.diagnostics
        );
    }

    #[test]
    fn multiline_call_backslash_continuation_and_multiline_string_suppressions() {
        let src = "\
import pandas as pd

def f(df):
    a = df['x'].apply(
        pd.Series,
    )  # xpx: ignore[pandas/apply-pd-series]
    b = df['y'].apply(pd.Series) \\
        .dropna()  # xpx: ignore[pandas/apply-pd-series]
    c = df['z'].apply(pd.Series).query(\"\"\"
        y > 1
    \"\"\")  # xpx: ignore[pandas/apply-pd-series]
    d = df['w'].apply(pd.Series).query(\"a \\
        b\")  # xpx: ignore[pandas/apply-pd-series]
    return a, b, c, d
";
        let rules =
            RuleSet::from_selectors(&["pandas/apply-pd-series".to_string()], &[]).expect("valid");
        let res = crate::check_source(src, Path::new("multiline.py"), &rules);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);

        // Multiline docstring diagnostic suppressed on closing triple-quote line.
        let doc_src = "\"\"\"Summary.\nFollows Smith et al. (2020).\n\"\"\"  # xpx: ignore[python/citation-outside-references]\n";
        let cit_rules =
            RuleSet::from_selectors(&["python/citation-outside-references".to_string()], &[])
                .expect("valid");
        let cfg = Config::with_citation_paths(".", ["doc.py"]);
        let doc_res =
            crate::check_source_with_config(doc_src, Path::new("doc.py"), &cit_rules, &cfg);
        assert!(doc_res.diagnostics.is_empty(), "{:?}", doc_res.diagnostics);
    }

    #[test]
    fn meta_rules_respect_explicit_select_ignore_and_severity_overrides() {
        let src = "x = 1  # xpx: ignore[python/import-alias]\ny = 2  # xpx: ignore[bad/rule]\n";
        let only_unused =
            RuleSet::from_selectors(&["xpx/unused-suppression".to_string()], &[]).expect("valid");
        let res_only_unused = crate::check_source(src, Path::new("sel.py"), &only_unused);
        assert!(
            res_only_unused.diagnostics.is_empty(),
            "selecting only xpx/unused-suppression must not emit xpx/invalid-suppression: {:?}",
            res_only_unused.diagnostics
        );

        let import_and_invalid = RuleSet::from_selectors(
            &[
                "python/import-alias".to_string(),
                "xpx/invalid-suppression".to_string(),
            ],
            &[],
        )
        .expect("valid");
        let res_combo = crate::check_source(src, Path::new("combo.py"), &import_and_invalid);
        assert_eq!(
            res_combo.diagnostics.len(),
            1,
            "{:?}",
            res_combo.diagnostics
        );
        assert_eq!(res_combo.diagnostics[0].rule.id, "xpx/invalid-suppression");

        let rules = RuleSet::from_selectors(
            &["python/import-alias".to_string()],
            &["xpx/unused-suppression".to_string()],
        )
        .expect("valid");
        let res = crate::check_source(
            "x = 1  # xpx: ignore[python/import-alias]\n",
            Path::new("ignored_meta.py"),
            &rules,
        );
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);

        let cfg = Config::parse_xpx_toml(
            "[rules]\n\"xpx/unused-suppression\" = \"error\"\n",
            Path::new("/proj"),
            None,
        )
        .expect("valid config");
        let active_rules =
            RuleSet::from_selectors(&["python/import-alias".to_string()], &[]).expect("valid");
        let promoted = crate::check_source_with_config(
            "x = 1  # xpx: ignore[python/import-alias]\n",
            Path::new("/proj/a.py"),
            &active_rules,
            &cfg,
        );
        assert_eq!(promoted.diagnostics.len(), 1);
        assert_eq!(promoted.diagnostics[0].rule.id, "xpx/unused-suppression");
        assert_eq!(promoted.diagnostics[0].severity, Severity::Error);
    }

    #[test]
    fn chained_multiline_strings_suppress_trailing_directive() {
        let mut src = String::new();
        for _ in 0..800 {
            src.push_str("hasattr(a, \"x\"); s = \"\"\"\n\"\"\"; ");
        }
        src.push_str("hasattr(a, \"x\")  # xpx: ignore[python/hasattr-probe]\n");
        let rules = RuleSet::from_selectors(&["python/hasattr-probe".to_string()], &[])
            .expect("valid rule");
        let res = crate::check_source(&src, Path::new("chained.py"), &rules);
        assert!(
            res.diagnostics.is_empty(),
            "trailing suppression should suppress chained multiline-string diagnostics cleanly: {:?}",
            res.diagnostics
        );
    }
}
