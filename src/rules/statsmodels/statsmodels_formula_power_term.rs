use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/statsmodels-formula-power-term",
    name: "statsmodels-formula-power-term",
    pack: Pack::Statsmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Wrap numeric predictor powers like x**2 in I(...) inside statsmodels OLS formulas.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(Expr::StringLiteral(formula_lit)) = call.arguments.find_argument_value("formula", 0)
    else {
        return;
    };
    let Some(part) = formula_lit.as_single_part_string() else {
        return;
    };

    let content_range = part.content_range();
    let content = checker.slice(content_range);
    let Some(rewritten) = rewrite_additive_power_terms(content) else {
        return;
    };

    let fix = Fix::unsafe_edit(Edit::range_replacement(rewritten, content_range));
    let message = "In a statsmodels OLS formula, x**2 expands interactions and does not square x. Write I(x**2) for a quadratic term.";
    checker.report_fact(
        &RULE,
        formula_lit.range(),
        message,
        Some(fix),
        Evidence::note(call.func.range(), "statsmodels OLS formula API"),
    );
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ascii_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && is_ident_start(bytes[0])
        && bytes[1..].iter().all(|&b| is_ident_continue(b))
}

/// Validates an additive formula `lhs ~ term + term + ...` and wraps every standalone predictor
/// power `<ident> ** <int >= 2>` (at parenthesis depth 0) in `I(...)`.
/// Returns `None` when the formula does not match the additive grammar or has no such power term.
fn rewrite_additive_power_terms(content: &str) -> Option<String> {
    if content.contains("@{") || content.contains("}@") {
        return None;
    }
    let tilde_idx = content.find('~')?;
    let lhs = content[..tilde_idx].trim();
    if !is_ascii_ident(lhs) {
        return None;
    }

    let rhs_offset = tilde_idx + 1;
    let rhs = &content[rhs_offset..];
    let term_spans = split_top_level_plus(rhs)?;
    let mut wrap_spans: Vec<(usize, usize)> = Vec::new();

    for (rel_start, rel_end) in term_spans {
        let raw = &rhs[rel_start..rel_end];
        let trimmed_start = rel_start + (raw.len() - raw.trim_start().len());
        let trimmed = rhs[trimmed_start..rel_end].trim_end();
        let trimmed_end = trimmed_start + trimmed.len();
        if trimmed.is_empty() {
            return None;
        }
        match classify_additive_term(trimmed)? {
            TermKind::PowerAtLeastTwo => {
                wrap_spans.push((rhs_offset + trimmed_start, rhs_offset + trimmed_end));
            }
            TermKind::OtherValid => {}
        }
    }

    if wrap_spans.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(content.len() + wrap_spans.len() * 3);
    let mut cursor = 0;
    for (start, end) in wrap_spans {
        out.push_str(&content[cursor..start]);
        out.push_str("I(");
        out.push_str(&content[start..end]);
        out.push(')');
        cursor = end;
    }
    out.push_str(&content[cursor..]);
    Some(out)
}

fn split_top_level_plus(rhs: &str) -> Option<Vec<(usize, usize)>> {
    let mut spans = Vec::new();
    let mut depth: u32 = 0;
    let mut start = 0;
    for (idx, ch) in rhs.char_indices() {
        match ch {
            '(' => {
                depth += 1;
                if depth > 2 {
                    return None;
                }
            }
            ')' => {
                depth = depth.checked_sub(1)?;
            }
            '+' if depth == 0 => {
                spans.push((start, idx));
                start = idx + 1;
            }
            '"' | '\'' | '\\' if depth > 0 => return None,
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    spans.push((start, rhs.len()));
    Some(spans)
}

enum TermKind {
    PowerAtLeastTwo,
    OtherValid,
}

fn classify_additive_term(term: &str) -> Option<TermKind> {
    if term == "0" || term == "1" {
        return Some(TermKind::OtherValid);
    }

    // Optional leading identifier followed by a parenthesized group (e.g. `I(z**2)` or `(a + b)**2`).
    if let Some(open_idx) = term.find('(') {
        let prefix = term[..open_idx].trim();
        if !prefix.is_empty() && !is_ascii_ident(prefix) {
            return None;
        }
        let close_idx = matching_close_paren(term, open_idx)?;
        let tail = term[close_idx + 1..].trim();
        if tail.is_empty() {
            return Some(TermKind::OtherValid);
        }
        let exp = tail.strip_prefix("**")?.trim();
        return parse_nonneg_int(exp).map(|_| TermKind::OtherValid);
    }

    // Plain identifier or `<ident> ** <digits>`.
    if let Some((ident, exp_raw)) = term.split_once("**") {
        let ident = ident.trim();
        let exp = exp_raw.trim();
        if !is_ascii_ident(ident) {
            return None;
        }
        let power = parse_nonneg_int(exp)?;
        return Some(if power >= 2 {
            TermKind::PowerAtLeastTwo
        } else {
            TermKind::OtherValid
        });
    }

    is_ascii_ident(term).then_some(TermKind::OtherValid)
}

fn matching_close_paren(s: &str, open_idx: usize) -> Option<usize> {
    let mut depth: u32 = 0;
    for (rel, ch) in s[open_idx..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(open_idx + rel);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_nonneg_int(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    Some(s.parse::<u64>().unwrap_or(u64::MAX))
}
