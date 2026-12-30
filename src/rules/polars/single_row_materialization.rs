use ruff_python_ast::{Expr, ExprCall, ExprContext, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::is_integer_literal;

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/single-row-materialization",
    name: "single-row-materialization",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid materializing every Python row to fetch one row.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr, method: &str) {
    let named = match (
        method,
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) {
        ("to_dicts", [], []) => true,
        ("rows", [], []) => false,
        ("rows", [], [keyword])
            if keyword
                .arg
                .as_ref()
                .is_some_and(|arg| arg.as_str() == "named") =>
        {
            let Expr::BooleanLiteral(value) = &keyword.value else {
                return;
            };
            value.value
        }
        _ => return,
    };
    let Some(Expr::Subscript(subscript)) = checker.semantic().current_expression_parent() else {
        return;
    };
    if subscript.ctx != ExprContext::Load || subscript.value.range() != call.range() {
        return;
    }
    let index = subscript.slice.as_ref();
    if !is_integer_literal(index)
        && !matches!(index, Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::USub | UnaryOp::UAdd) && is_integer_literal(&unary.operand))
    {
        return;
    }
    let is_frame = |expr: &Expr| {
        matches!(expr, Expr::Call(frame) if ["DataFrame", "read_parquet", "read_csv", "read_ipc", "read_ndjson"]
            .iter().any(|member| super::is_polars(checker, &frame.func, member)))
    };
    if !is_frame(receiver) && !checker.all_assignments_match(receiver, is_frame) {
        return;
    }
    let message = if named {
        "This builds Python objects for every row. Use row(index, named=True) to fetch one row."
    } else {
        "This builds Python objects for every row. Use row(index) to fetch one row."
    };
    checker.report(&RULE, subscript.range(), message);
}
