use std::path::Path;
use std::sync::LazyLock;

use ruff_python_ast::token::Tokens;
use ruff_python_index::Indexer;
use ruff_source_file::LineIndex;
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::FxHashMap;

use crate::config::Config;
use crate::diagnostic::Diagnostic;
use crate::registry::{FixSafety, Pack, RuleMeta, RuleSet, Severity, all_rules};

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
    Unknown,
}

fn resolve_rule_id(raw: &str) -> ResolvedRule {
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

#[derive(Debug, Default)]
struct ParsedSuppressions {
    entries: Vec<SuppressionEntry>,
    by_line: FxHashMap<usize, Vec<usize>>,
    invalid: Vec<InvalidSuppression>,
    multiline_strings: Vec<TextRange>,
}

impl ParsedSuppressions {
    fn from_tokens(source: &str, tokens: &Tokens, locator: &LineIndex) -> Self {
        let mut parsed = Self::default();
        for token in tokens {
            if token.kind().is_comment() {
                let text = &source[token.range()];
                if !text.contains("xpx:") {
                    continue;
                }
                let line = locator.line_index(token.start()).get();
                parsed.parse_comment_token(text, token.start(), line);
            } else if token.kind() == ruff_python_ast::token::TokenKind::String
                && token.is_triple_quoted_string()
            {
                parsed.multiline_strings.push(token.range());
            }
        }
        parsed
    }

    fn parse_comment_token(&mut self, text: &str, token_start: TextSize, line: usize) {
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
            let Some(after_kw_str) = text[kw_start..].strip_prefix("ignore") else {
                cursor = after_xpx;
                continue;
            };
            let after_kw = text.len() - after_kw_str.len();
            if after_kw_str
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                cursor = after_kw;
                continue;
            }

            let bracket_pos = skip_hspaces(text, after_kw);
            if !text[bracket_pos..].starts_with('[') {
                let end = text[bracket_pos..]
                    .find('#')
                    .map_or(text.len(), |i| bracket_pos + i);
                let trimmed_end = text[..end].trim_end().len();
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, hash_pos, trimmed_end.max(after_kw)),
                    message: "Malformed `# xpx: ignore` directive; expected `# xpx: ignore[<pack>/<rule>]`.".to_string(),
                });
                cursor = end;
                continue;
            }

            let inner_start = bracket_pos + 1;
            let Some(rel_close) = text[inner_start..].find(']') else {
                self.invalid.push(InvalidSuppression {
                    range: sub_range(token_start, hash_pos, text.trim_end().len()),
                    message: "Unclosed `[` in `# xpx: ignore[...]` directive.".to_string(),
                });
                break;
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

            self.parse_rule_list(text, token_start, inner_start, close_pos, line);

            let trailing_start = skip_hspaces(text, after_close);
            if text[trailing_start..].starts_with('#') {
                cursor = trailing_start;
            } else {
                // Trailing explanation (e.g. `-- reason` or prose) owns the rest of the comment.
                break;
            }
        }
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
        match resolve_rule_id(token) {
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
            ResolvedRule::Unknown => {
                self.invalid.push(InvalidSuppression {
                    range,
                    message: format!("Unknown rule ID `{token}` in `# xpx: ignore[...]`; use `xpx rules` to list valid rule IDs."),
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
                out.push(Diagnostic {
                    rule: &INVALID_SUPPRESSION_RULE,
                    severity,
                    path: ctx.path.to_path_buf(),
                    range: item.range,
                    location,
                    message: item.message,
                    fix: None,
                });
            }
        }

        if ctx.rule_set.is_meta_rule_enabled(&UNUSED_SUPPRESSION_RULE) {
            let severity = ctx
                .config
                .effective_severity(&UNUSED_SUPPRESSION_RULE, UNUSED_SUPPRESSION_RULE.severity);
            for entry in self.entries {
                if entry.used || !ctx.rule_set.is_enabled(entry.target_rule) {
                    continue;
                }
                let location = ctx.locator.line_column(entry.range.start(), ctx.source);
                out.push(Diagnostic {
                    rule: &UNUSED_SUPPRESSION_RULE,
                    severity,
                    path: ctx.path.to_path_buf(),
                    range: entry.range,
                    location,
                    message: format!(
                        "Unused `# xpx: ignore[{}]` suppression on line {}.",
                        entry.target_rule.id, entry.line
                    ),
                    fix: None,
                });
            }
        }
    }
}

struct MetaEmitContext<'a> {
    source: &'a str,
    path: &'a Path,
    locator: &'a LineIndex,
    rule_set: &'a RuleSet,
    config: &'a Config,
}

pub(crate) struct SuppressionContext<'a> {
    pub source: &'a str,
    pub tokens: &'a Tokens,
    pub path: &'a Path,
    pub locator: &'a LineIndex,
    pub indexer: &'a Indexer,
    pub rule_set: &'a RuleSet,
    pub config: &'a Config,
}

/// Filter suppressed diagnostics in place and append any `xpx/invalid-suppression` or
/// `xpx/unused-suppression` diagnostics.
pub(crate) fn apply_suppressions(ctx: &SuppressionContext<'_>, diagnostics: &mut Vec<Diagnostic>) {
    let mut parsed = ParsedSuppressions::from_tokens(ctx.source, ctx.tokens, ctx.locator);
    if parsed.entries.is_empty() && parsed.invalid.is_empty() {
        return;
    }

    let continuation_lines = build_continuation_line_set(ctx.indexer, ctx.locator);
    let mut candidates = Vec::with_capacity(6);

    diagnostics.retain(|diag| {
        collect_candidate_lines(
            diag.range,
            ctx,
            &parsed.multiline_strings,
            &continuation_lines,
            &mut candidates,
        );
        !parsed.suppress_diagnostic(&candidates, diag.rule.id)
    });

    let meta_ctx = MetaEmitContext {
        source: ctx.source,
        path: ctx.path,
        locator: ctx.locator,
        rule_set: ctx.rule_set,
        config: ctx.config,
    };
    parsed.emit_meta_diagnostics(&meta_ctx, diagnostics);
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
    let parsed = ParsedSuppressions::from_tokens(source, tokens, &locator);
    let mut diagnostics = Vec::new();
    let meta_ctx = MetaEmitContext {
        source,
        path,
        locator: &locator,
        rule_set,
        config,
    };
    parsed.emit_meta_diagnostics(&meta_ctx, &mut diagnostics);
    diagnostics
}

fn build_continuation_line_set(indexer: &Indexer, locator: &LineIndex) -> Vec<usize> {
    let mut lines: Vec<usize> = indexer
        .continuation_line_starts()
        .iter()
        .map(|&offset| locator.line_index(offset).get())
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

fn resolve_continuation_line(mut line: usize, continuation_lines: &[usize]) -> usize {
    while continuation_lines.binary_search(&line).is_ok() {
        line += 1;
    }
    line
}

fn push_unique_line(out: &mut Vec<usize>, line: usize) {
    if !out.contains(&line) {
        out.push(line);
    }
}

fn enclosing_multiline_string(
    offset: TextSize,
    multiline_strings: &[TextRange],
    indexer: &Indexer,
) -> Option<TextRange> {
    if let Some(fstr) = indexer.interpolated_string_ranges().outermost(offset) {
        return Some(fstr);
    }
    multiline_strings
        .binary_search_by(|range| {
            if range.contains(offset) {
                std::cmp::Ordering::Equal
            } else if range.end() <= offset {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        })
        .ok()
        .map(|idx| multiline_strings[idx])
}

fn collect_candidate_lines(
    range: TextRange,
    ctx: &SuppressionContext<'_>,
    multiline_strings: &[TextRange],
    continuation_lines: &[usize],
    out: &mut Vec<usize>,
) {
    out.clear();
    let start_line = ctx.locator.line_index(range.start()).get();
    push_unique_line(out, start_line);
    push_unique_line(
        out,
        resolve_continuation_line(start_line, continuation_lines),
    );

    let end_offset = if range.is_empty() {
        range.start()
    } else {
        (range.end() - TextSize::from(1)).max(range.start())
    };
    let end_line = ctx.locator.line_index(end_offset).get();
    push_unique_line(out, end_line);
    push_unique_line(out, resolve_continuation_line(end_line, continuation_lines));

    if let Some(str_range) =
        enclosing_multiline_string(range.start(), multiline_strings, ctx.indexer)
    {
        let str_end = if str_range.is_empty() {
            str_range.start()
        } else {
            (str_range.end() - TextSize::from(1)).max(str_range.start())
        };
        let str_end_line = ctx.locator.line_index(str_end).get();
        push_unique_line(out, str_end_line);
        push_unique_line(
            out,
            resolve_continuation_line(str_end_line, continuation_lines),
        );
    }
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
    return df['x'].apply(pd.Series)  # type: ignore[arg-type]  # xpx: ignore[pandas/apply-pd-series] -- ok
";
        let rules = RuleSet::from_selectors(
            &[
                "python/import-alias".to_string(),
                "pandas/apply-pd-series".to_string(),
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
    fn reports_unused_duplicate_unknown_ambiguous_pack_and_malformed_suppressions() {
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
        // Lines 6-9: malformed directives.
        for line in 6..=9 {
            assert!(
                summary
                    .iter()
                    .any(|(l, id, _)| *l == line && *id == "xpx/invalid-suppression"),
                "expected invalid-suppression on line {line}: {summary:?}"
            );
        }
    }

    #[test]
    fn disabled_rule_suppression_is_not_reported_unused_but_inactive_pack_is() {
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
    }

    #[test]
    fn multiline_call_backslash_continuation_and_multiline_docstring_suppressions() {
        let src = "\
import pandas as pd

def f(df):
    a = df['x'].apply(
        pd.Series,
    )  # xpx: ignore[pandas/apply-pd-series]
    b = df['y'].apply(pd.Series) \\
        .dropna()  # xpx: ignore[pandas/apply-pd-series]
    return a, b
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
    fn meta_rules_respect_ignore_and_severity_overrides() {
        let src = "x = 1  # xpx: ignore[python/import-alias]\n";
        let rules = RuleSet::from_selectors(
            &["python/import-alias".to_string()],
            &["xpx/unused-suppression".to_string()],
        )
        .expect("valid");
        let res = crate::check_source(src, Path::new("ignored_meta.py"), &rules);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);

        let cfg = Config::parse_xpx_toml(
            "[rules]\n\"xpx/unused-suppression\" = \"error\"\n",
            Path::new("/proj"),
            None,
        )
        .expect("valid config");
        let active_rules =
            RuleSet::from_selectors(&["python/import-alias".to_string()], &[]).expect("valid");
        let promoted =
            crate::check_source_with_config(src, Path::new("/proj/a.py"), &active_rules, &cfg);
        assert_eq!(promoted.diagnostics.len(), 1);
        assert_eq!(promoted.diagnostics[0].rule.id, "xpx/unused-suppression");
        assert_eq!(promoted.diagnostics[0].severity, Severity::Error);
    }
}
