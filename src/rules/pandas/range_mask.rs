use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{CmpOp, Expr, ExprBinOp, Operator};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_repeatable, range_in_parent, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/range-mask",
    name: "range-mask",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "State a range once with `between(low, high)`.",
};

/// Check `(df["a"] >= 10) & (df["a"] <= 20)`.
pub fn check<'a>(checker: &mut Checker<'a>, binary: &'a ExprBinOp) {
    if !checker.is_rule_enabled(&RULE) || binary.op != Operator::BitAnd {
        return;
    }
    let (Expr::Compare(lower), Expr::Compare(upper)) =
        (binary.left.as_ref(), binary.right.as_ref())
    else {
        return;
    };
    let (Some((column, from, low)), Some((other, to, high))) =
        (lower.as_single(), upper.as_single())
    else {
        return;
    };
    let inclusive = match (from, to) {
        (CmpOp::GtE, CmpOp::LtE) => "",
        (CmpOp::GtE, CmpOp::Lt) => ", inclusive=\"left\"",
        (CmpOp::Gt, CmpOp::LtE) => ", inclusive=\"right\"",
        (CmpOp::Gt, CmpOp::Lt) => ", inclusive=\"neither\"",
        _ => return,
    };
    if !matches!(column, Expr::Subscript(_) | Expr::Attribute(_))
        || ComparableExpr::from(column) != ComparableExpr::from(other)
        || is_index_or_array(column)
    {
        return;
    }
    let text = format!(
        "{}.between({}, {}{inclusive})",
        checker.slice(range_in_parent(checker, column, lower.into())),
        checker.slice(range_in_parent(checker, low, lower.into())),
        checker.slice(range_in_parent(checker, high, upper.into())),
    );
    let message = format!("between() states the range once. Write {text}.");
    let fix = is_repeatable(column)
        .then(|| replacement(checker, binary.range(), text))
        .flatten();
    checker.report_full(&RULE, RULE.severity, binary.range(), message, fix);
}

/// Returns `true` for `df.index`, `df.index.hour`, `df.columns` and `df["a"].values`, which have no
/// `between`.
fn is_index_or_array(expr: &Expr) -> bool {
    let is_wanted = |name: &str| matches!(name, "index" | "columns" | "values" | "array");
    match expr {
        Expr::Name(name) => is_wanted(name.id.as_str()),
        Expr::Attribute(attr) => is_wanted(attr.attr.as_str()) || is_index_or_array(&attr.value),
        Expr::Subscript(subscript) => is_index_or_array(&subscript.value),
        Expr::Call(call) => is_index_or_array(&call.func),
        _ => false,
    }
}
