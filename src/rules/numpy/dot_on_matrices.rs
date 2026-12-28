use super::{argument_range, grouped_operand, numpy_attr, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/dot-on-matrices",
    name: "dot-on-matrices",
    pack: Pack::Numpy,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Use the matrix multiplication operator for two-dimensional arrays.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let [left, right] = args.args.as_ref() else {
        return;
    };
    if !args.keywords.is_empty()
        || left.is_starred_expr()
        || right.is_starred_expr()
        || numpy_attr(checker, &call.func).is_none()
    {
        return;
    }
    let operand = |e: &Expr| {
        let range = argument_range(checker, e, args);
        grouped_operand(checker, e, range)
    };
    let product = format!("{} @ {}", operand(left), operand(right));
    let wrap = match checker.semantic().current_expression_parent() {
        Some(Expr::Attribute(a)) => a.value.range() == call.range(),
        Some(Expr::Subscript(s)) => s.value.range() == call.range(),
        Some(Expr::Call(c)) => c.func.range() == call.range(),
        Some(Expr::UnaryOp(_) | Expr::Await(_)) => true,
        Some(Expr::BinOp(b)) => {
            b.op == Operator::Pow
                || b.right.range() == call.range()
                    && matches!(
                        b.op,
                        Operator::Mult
                            | Operator::Div
                            | Operator::FloorDiv
                            | Operator::Mod
                            | Operator::MatMult
                    )
        }
        _ => false,
    };
    let touches_keyword = checker
        .tokens()
        .after(call.end())
        .first()
        .is_some_and(|t| t.start() == call.end() && t.kind().is_keyword());
    let text = if wrap || touches_keyword || product.contains(['\n', '\r']) {
        format!("({product})")
    } else {
        product
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "For 2-D arrays, use @ for matrix multiplication.",
        unsafe_replacement(checker, call, text),
    );
}
