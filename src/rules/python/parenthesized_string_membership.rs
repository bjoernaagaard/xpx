use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{CmpOp, Expr, ExprCompare};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/parenthesized-string-membership",
    name: "parenthesized-string-membership",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid parenthesized string literals in membership tests where parentheses do not make a tuple.",
};

const IN_MESSAGE: &str = "These parentheses do not make a tuple, so `in` performs a substring \
    test that is True for empty strings and substrings. If you intended a whole-string \
    comparison, use `==` or add a comma for a one-item tuple; if a substring test is intended, \
    remove the parentheses.";

const NOT_IN_MESSAGE: &str = "These parentheses do not make a tuple, so `not in` performs a \
    substring test that is False for empty strings and substrings. If you intended a whole-string \
    comparison, use `!=` or add a comma for a one-item tuple; if a substring test is intended, \
    remove the parentheses.";

pub fn check(checker: &mut Checker<'_>, cmp: &ExprCompare) {
    let Some((left, op @ (CmpOp::In | CmpOp::NotIn), right @ Expr::StringLiteral(string))) =
        cmp.as_single()
    else {
        return;
    };
    if left.is_string_literal_expr()
        || string.value.is_implicit_concatenated()
        || string.value.to_str().chars().nth(1).is_none()
    {
        return;
    }
    let Some(paren_range) = parenthesized_range(right.into(), cmp.into(), checker.tokens()) else {
        return;
    };
    if checker.slice(paren_range).contains(['\n', '\r']) {
        return;
    }
    let message = match op {
        CmpOp::In => IN_MESSAGE,
        CmpOp::NotIn => NOT_IN_MESSAGE,
        _ => return,
    };
    checker.report(&RULE, paren_range, message);
}
