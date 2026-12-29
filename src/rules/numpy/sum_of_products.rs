use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/sum-of-products",
    name: "sum-of-products",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Avoid allocating products or squares before a reduction.",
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
    use ruff_python_ast::{Expr, ExprCall, Operator, helpers::any_over_expr};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some(arg @ (Expr::BinOp(_) | Expr::Call(_))) = one_arg(call) else {
            return;
        };
        let Some(attr) = verified_numpy_attr(checker, call) else {
            return;
        };
        if attr.attr.as_str() == "mean" {
            if let Expr::BinOp(op) = arg
                && op.op == Operator::Pow
                && checker.slice(&*op.right) == "2"
                && matches!(&*op.left, Expr::BinOp(diff) if diff.op == Operator::Sub)
            {
                let mut diagnostic = checker.diagnostic(&RULE, call.range(),
                    "This allocates squared differences. For d = a - b, consider numpy.vdot(d, d) / d.size.");
                diagnostic.evidence.push(numpy_evidence(
                    &*call.func,
                    "numpy.mean of squared differences",
                ));
                checker.emit(diagnostic);
            }
            return;
        }
        let under_sqrt = checker
            .semantic()
            .current_expression_parent()
            .and_then(Expr::as_call_expr)
            .is_some_and(|parent| {
                one_arg(parent).is_some()
                    && parent
                        .func
                        .as_attribute_expr()
                        .is_some_and(|a| a.attr.as_str() == "sqrt")
            });
        let (a, b, square) = match arg {
            Expr::BinOp(op) if op.op == Operator::Mult => {
                if (under_sqrt && same(&op.left, &op.right))
                    || excluded(&op.left)
                    || excluded(&op.right)
                {
                    return;
                }
                (&*op.left, &*op.right, false)
            }
            _ if !under_sqrt => {
                let Some(x) = square_operand(checker, arg) else {
                    return;
                };
                if any_over_expr(x, Expr::is_call_expr) {
                    return;
                }
                (x, x, true)
            }
            _ => return,
        };
        let Some(facts) = checker.facts() else { return };
        let proven = |x: &'a Expr| {
            let array = array_facts(facts, x);
            array.kind == ValueKind::Array
                && array.dtype == ArrayDtype::RealFloat
                && array.pure
                && (if square {
                    x.is_name_expr()
                } else {
                    array.ndim == Some(1)
                })
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Consider numpy.vdot instead of allocating an array of products to sum.",
        );
        let mut exact = false;
        if proven(a) && proven(b) {
            diagnostic
                .evidence
                .push(numpy_evidence(a, "Real floating-point NumPy array"));
            if !square {
                diagnostic
                    .evidence
                    .push(numpy_evidence(b, "1-D real floating-point NumPy array"));
            }
            exact = exact_shape(checker, a)
                .is_some_and(|shape| square || exact_shape(checker, b).as_ref() == Some(&shape));
        } else {
            diagnostic.evidence.push(numpy_evidence(
                &*call.func,
                "numpy.sum of products; dtype and broadcasting unchecked",
            ));
        }
        let np = checker.slice(&*attr.value);
        let a = grouped_operand(checker, a, a.range());
        let b = grouped_operand(checker, b, b.range());
        diagnostic.fix = numpy_edit(checker, call.range(), format!("{np}.vdot({a}, {b})"), exact);
        checker.emit(diagnostic);
    }

    fn excluded(expr: &Expr) -> bool {
        matches!(expr, Expr::NumberLiteral(_) | Expr::UnaryOp(_))
            || any_over_expr(expr, |e| match e {
                Expr::Compare(_) | Expr::NoneLiteral(_) | Expr::If(_) => true,
                Expr::Name(name) => name.id.starts_with("conj") || name.id == "newaxis",
                Expr::Attribute(attr) => {
                    attr.attr.starts_with("conj") || attr.attr.as_str() == "newaxis"
                }
                Expr::Call(call) => call.func.as_attribute_expr().is_some_and(|attr| {
                    matches!(
                        attr.attr.as_str(),
                        "less"
                            | "greater"
                            | "equal"
                            | "not_equal"
                            | "isnan"
                            | "isfinite"
                            | "isinf"
                            | "isclose"
                    ) || attr.attr.starts_with("logical_")
                }),
                _ => false,
            })
    }
}
