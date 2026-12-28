use super::{argument_range, linalg, numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/inv-then-multiply",
    name: "inv-then-multiply",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Solve linear systems directly instead of multiplying by an inverse.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let Some((inv, rhs)) = operands(checker, expr) else {
        return;
    };
    let Some(matrix) = one_arg(inv) else { return };
    let Some(attr) = linalg(checker, inv) else {
        return;
    };
    if attr.attr.as_str() != "inv" {
        return;
    }
    let text = format!(
        "{}.solve({}, {rhs})",
        checker.slice(&*attr.value),
        checker.slice(argument_range(checker, matrix, &inv.arguments))
    );
    let fix = if matrix.is_generator_expr() {
        None
    } else {
        unsafe_replacement(checker, expr, text)
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        expr.range(),
        "Use numpy.linalg.solve instead of forming an inverse. Solving directly reduces rounding error.",
        fix,
    );
}

fn operands<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<(&'a ExprCall, String)> {
    let chained_left = matches!(
        checker.semantic().current_expression_parent(),
        Some(Expr::BinOp(p)) if p.op == Operator::MatMult && p.left.range() == expr.range()
    );
    match expr {
        Expr::BinOp(b) if b.op == Operator::MatMult => {
            let right = parenthesized_range(b.right.as_ref().into(), b.into(), checker.tokens())
                .unwrap_or_else(|| b.right.range());
            if let Expr::BinOp(left) = &*b.left
                && left.op == Operator::MatMult
            {
                let inv = left.left.as_call_expr()?;
                let middle =
                    parenthesized_range(left.right.as_ref().into(), left.into(), checker.tokens())
                        .unwrap_or_else(|| left.right.range());
                Some((
                    inv,
                    format!("{} @ {}", checker.slice(middle), checker.slice(right)),
                ))
            } else if !chained_left {
                Some((b.left.as_call_expr()?, checker.slice(right).to_owned()))
            } else {
                None
            }
        }
        Expr::Call(c) if c.arguments.keywords.is_empty() => {
            let attr = c.func.as_attribute_expr()?;
            if attr.attr.as_str() != "dot" {
                return None;
            }
            let (inv, rhs) = match c.arguments.args.as_ref() {
                [arg] => (attr.value.as_call_expr()?, arg),
                [Expr::Call(inv), arg] if numpy_attr(checker, &c.func).is_some() => (inv, arg),
                _ => return None,
            };
            if rhs.is_starred_expr() || rhs.is_generator_expr() {
                return None;
            }
            Some((
                inv,
                checker
                    .slice(argument_range(checker, rhs, &c.arguments))
                    .to_owned(),
            ))
        }
        _ => None,
    }
}
