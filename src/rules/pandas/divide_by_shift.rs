use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprBinOp, Int, Number, Operator};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{method_call, replacement, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/divide-by-shift",
    name: "divide-by-shift",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute the relative change from an earlier row with `pct_change()`.",
};

/// Check `s / s.shift(n) - 1` and `(s - s.shift(n)) / s.shift(n)`.
pub fn check<'a>(checker: &mut Checker<'a>, binary: &'a ExprBinOp) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::BinOp(inner) = binary.left.as_ref() else {
        return;
    };
    let is_change = match (binary.op, inner.op) {
        (Operator::Sub, Operator::Div) => matches!(
            binary.right.as_ref(),
            Expr::NumberLiteral(number) if matches!(&number.value, Number::Int(one) if *one == Int::ONE)
        ),
        (Operator::Div, Operator::Sub) => is_same(&inner.right, &binary.right),
        _ => false,
    };
    if !is_change {
        return;
    }
    let shifted = inner.right.as_ref();
    let Some((shift, arguments)) = method_call(shifted) else {
        return;
    };
    let periods = match (arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ([], []) => "",
        ([periods], []) if is_name_or_integer(periods) => checker.slice(periods),
        _ => return,
    };
    if shift.attr.as_str() != "shift" || !is_same(&inner.left, &shift.value) {
        return;
    }

    let text = format!(
        "{}.pct_change({periods})",
        checker.slice(value_range(checker, shift))
    );
    let message = format!(
        "pct_change({periods}) is the change from the earlier row as a share of it. Write {text}."
    );
    let fix = replacement(checker, binary.range(), text);
    checker.report_full(&RULE, RULE.severity, binary.range(), message, fix);
}

fn is_same(left: &Expr, right: &Expr) -> bool {
    ComparableExpr::from(left) == ComparableExpr::from(right)
}

fn is_name_or_integer(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::NumberLiteral(number) => matches!(number.value, Number::Int(_)),
        _ => false,
    }
}
