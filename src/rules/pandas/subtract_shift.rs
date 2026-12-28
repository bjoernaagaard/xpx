use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Arguments, Expr, ExprBinOp, Int, Number, Operator, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{method_call, parenthesized_if_multiline, replacement, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/subtract-shift",
    name: "subtract-shift",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute the difference from the previous row with `diff()`.",
};

/// Check `s - s.shift()`.
pub fn check<'a>(checker: &mut Checker<'a>, binary: &'a ExprBinOp) {
    if !checker.is_rule_enabled(&RULE) || binary.op != Operator::Sub {
        return;
    }
    let Some((shift, arguments)) = method_call(&binary.right) else {
        return;
    };
    if shift.attr.as_str() != "shift"
        || !moves_one_row(arguments)
        || is_boolean(&binary.left)
        || ComparableExpr::from(&binary.left) != ComparableExpr::from(&shift.value)
    {
        return;
    }
    let range = value_range(checker, shift);
    let message = format!(
        "diff() is the difference from the previous row. Write {}.diff().",
        checker.slice(range)
    );
    let receiver = parenthesized_if_multiline(checker, &shift.value, range);
    let fix = replacement(checker, binary.range(), format!("{receiver}.diff()"));
    checker.report_full(&RULE, RULE.severity, binary.range(), message, fix);
}

/// `shift()`, `shift(1)` or `shift(periods=1)`.
fn moves_one_row(arguments: &Arguments) -> bool {
    arguments.is_empty()
        || (arguments.len() == 1
            && matches!(
                arguments.find_argument_value("periods", 0),
                Some(Expr::NumberLiteral(periods)) if matches!(&periods.value, Number::Int(rows) if *rows == Int::ONE)
            ))
}

/// `diff` gives booleans for a boolean column, where the subtraction gives numbers.
fn is_boolean(expr: &Expr) -> bool {
    match expr {
        Expr::Compare(_) | Expr::BoolOp(_) => true,
        Expr::UnaryOp(unary) => unary.op == UnaryOp::Not,
        _ => false,
    }
}
