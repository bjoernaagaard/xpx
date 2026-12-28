use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprBinOp, Operator};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    builtin_argument, is_repeatable, method_call, parenthesized_if_multiline, replacement,
    value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/value-counts-share",
    name: "value-counts-share",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Get shares from `value_counts(normalize=True)` instead of dividing by the length.",
};

/// Check `s.value_counts() / len(s)` and `s.value_counts() / s.size`.
pub fn check<'a>(checker: &mut Checker<'a>, binary: &'a ExprBinOp) {
    if !checker.is_rule_enabled(&RULE) || binary.op != Operator::Div {
        return;
    }
    let Some((counts, arguments)) = method_call(&binary.left) else {
        return;
    };
    if counts.attr.as_str() != "value_counts" || !arguments.is_empty() {
        return;
    }
    let Some(counted) = counted_values(checker, &binary.right) else {
        return;
    };
    if ComparableExpr::from(counted) != ComparableExpr::from(&counts.value) {
        return;
    }
    let range = value_range(checker, counts);
    let message = format!(
        "value_counts(normalize=True) returns the shares directly. Write {}.value_counts(normalize=True).",
        checker.slice(range)
    );
    let receiver = parenthesized_if_multiline(checker, &counts.value, range);
    // Two calls can give two values, and the length of a `groupby` is its number of groups.
    let fix = is_repeatable(counted)
        .then(|| {
            replacement(
                checker,
                binary.range(),
                format!("{receiver}.value_counts(normalize=True)"),
            )
        })
        .flatten();
    checker.report_full(&RULE, RULE.severity, binary.range(), message, fix);
}

/// `s` in `len(s)` and `s.size`.
fn counted_values<'a>(checker: &Checker<'_>, total: &'a Expr) -> Option<&'a Expr> {
    match total {
        Expr::Attribute(attr) if attr.attr.as_str() == "size" => Some(&attr.value),
        _ => builtin_argument(checker, total, "len"),
    }
}
