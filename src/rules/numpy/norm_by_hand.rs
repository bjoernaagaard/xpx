use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/norm-by-hand",
    name: "norm-by-hand",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Use a norm instead of allocating and summing squares.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use ruff_text_size::Ranged;

    use crate::rules::numpy::{
        exact_shape, grouped_operand, numpy_edit, numpy_evidence, one_arg, same, square_operand,
        verified_numpy_attr,
    };
    use crate::types::{ArrayDtype, ValueKind, array_facts};
    use ruff_python_ast::{Expr, ExprCall, Operator};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some(sum) = one_arg(call).and_then(Expr::as_call_expr) else {
            return;
        };
        let Some(method) = sum
            .func
            .as_attribute_expr()
            .filter(|m| m.attr.as_str() == "sum")
        else {
            return;
        };
        let Some(sqrt) = verified_numpy_attr(checker, call) else {
            return;
        };
        let squares = if sum.arguments.is_empty() {
            if !method.value.is_bin_op_expr() {
                return;
            }
            &*method.value
        } else {
            let Some(expr) = one_arg(sum) else {
                return;
            };
            if verified_numpy_attr(checker, sum).is_none() {
                return;
            }
            expr
        };
        let x = match squares {
            Expr::BinOp(op) if op.op == Operator::Mult && same(&op.left, &op.right) => &*op.left,
            _ => {
                let Some(x) = square_operand(checker, squares) else {
                    return;
                };
                x
            }
        };
        let Some(facts) = checker.facts() else {
            return;
        };
        let array = array_facts(facts, x);
        let proven = x.is_name_expr()
            && array.kind == ValueKind::Array
            && array.dtype == ArrayDtype::RealFloat
            && array.pure;
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Use numpy.linalg.norm instead of building and summing an array of squares.",
        );
        diagnostic.evidence.push(if proven {
            numpy_evidence(x, "Real floating-point NumPy array")
        } else {
            numpy_evidence(
                &*call.func,
                "numpy.sqrt of a sum of squares; dtype and rounding unchecked",
            )
        });
        let np = checker.slice(&*sqrt.value);
        let operand = grouped_operand(checker, x, x.range());
        diagnostic.fix = numpy_edit(
            checker,
            call.range(),
            format!("{np}.linalg.norm({operand})"),
            proven && exact_shape(checker, x).is_some(),
        );
        checker.emit(diagnostic);
    }
}
