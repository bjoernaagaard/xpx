use super::{numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, Number, Operator, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/expm1-log1p",
    name: "expm1-log1p",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use expm1 and log1p near zero to reduce rounding error.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let one = |e: &Expr| e.is_number_literal_expr() && matches!(checker.slice(e), "1" | "1.0");
    let text = match expr {
        Expr::BinOp(b) if b.op == Operator::Sub => {
            let (exp, prefix) = if one(&b.right) {
                (&*b.left, "")
            } else if one(&b.left) {
                (&*b.right, "-")
            } else {
                return;
            };
            let Some(call) = exp.as_call_expr() else {
                return;
            };
            let Some(arg) = one_arg(call) else { return };
            if numeric(arg) {
                return;
            }
            let Some(attr) = numpy_attr(checker, &call.func) else {
                return;
            };
            if attr.attr.as_str() != "exp" {
                return;
            }
            format!(
                "{prefix}{}.expm1{}",
                checker.slice(&*attr.value),
                checker.slice(&call.arguments)
            )
        }
        Expr::Call(call) if let Some(Expr::BinOp(b)) = one_arg(call) => {
            let Some(attr) = numpy_attr(checker, &call.func) else {
                return;
            };
            if attr.attr.as_str() != "log" {
                return;
            }
            let (x, sign) = match b.op {
                Operator::Add if one(&b.left) => (&*b.right, ""),
                Operator::Add if one(&b.right) => (&*b.left, ""),
                Operator::Sub if one(&b.left) => (&*b.right, "-"),
                _ => return,
            };
            let grouped = parenthesized_range(x.into(), b.into(), checker.tokens());
            if sign.is_empty() {
                if numeric(x)
                    || matches!(x, Expr::Call(c) if matches!(&*c.func, Expr::Attribute(a) if a.attr.as_str() == "exp"))
                {
                    return;
                }
            } else if grouped.is_none()
                && !matches!(
                    x,
                    Expr::Name(_) | Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_)
                )
            {
                return;
            }
            format!(
                "{}.log1p({sign}{})",
                checker.slice(&*attr.value),
                checker.slice(grouped.unwrap_or_else(|| x.range()))
            )
        }
        _ => return,
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        expr.range(),
        "Use expm1 or log1p to preserve precision near zero.",
        unsafe_replacement(checker, expr, text),
    );
}

fn numeric(expr: &Expr) -> bool {
    let e = if let Expr::UnaryOp(u) = expr {
        &*u.operand
    } else {
        expr
    };
    matches!(e, Expr::NumberLiteral(n) if matches!(n.value, Number::Int(_) | Number::Float(_)))
}
