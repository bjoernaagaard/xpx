use ruff_python_ast::{CmpOp, Expr, ExprCompare};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_name_word, is_dict_name, range_in_parent, replacement, single_index};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/in-column",
    name: "in-column",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare the values of a column, because `in` looks among its index labels.",
};

/// Check `2 in df["a"]`.
pub fn check<'a>(checker: &mut Checker<'a>, compare: &'a ExprCompare) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((value, op @ (CmpOp::In | CmpOp::NotIn), column)) = compare.as_single() else {
        return;
    };
    let Some((frame, Expr::StringLiteral(_) | Expr::FString(_))) = single_index(column) else {
        return;
    };
    // A name without such a word more often holds a nested dict or a text.
    if !has_name_word(frame, &["df", "frame"]) || is_dict_name(checker, frame) {
        return;
    }
    let column = checker.slice(range_in_parent(checker, column, compare.into()));
    let value = checker.slice(range_in_parent(checker, value, compare.into()));
    let is_found = format!("({column} == {value}).any()");
    let (message, text) = if *op == CmpOp::In {
        (
            format!(
                "The in operator on a column checks its index labels, not its values. Write \
                 {is_found}, or {column}.isin(values) for many values."
            ),
            is_found,
        )
    } else {
        (
            format!(
                "The not in operator on a column checks its index labels, not its values. Write \
                 not {is_found}."
            ),
            format!("not {is_found}"),
        )
    };
    let fix = replacement(checker, compare.range(), text);
    checker.report_full(&RULE, RULE.severity, compare.range(), message, fix);
}
