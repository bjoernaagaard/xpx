use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    BoolOp, Expr, ExprSubscript, Number, Operator, UnaryOp,
    helpers::{any_over_expr, is_dotted_name},
};
use ruff_text_size::Ranged;

use super::{elementwise_comparison, has_comment};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/array-truth-value",
    name: "array-truth-value",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Combine array masks with elementwise operators.",
};

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    if !matches!(&*sub.value, Expr::Name(_) | Expr::Attribute(_)) {
        return;
    }
    let mask = &*sub.slice;
    let bitwise = |expr: &Expr| matches!(expr, Expr::BinOp(b) if matches!(b.op, Operator::BitAnd | Operator::BitOr));
    match mask {
        Expr::BoolOp(_) => {}
        Expr::UnaryOp(u) if u.op == UnaryOp::Not => {}
        Expr::Compare(c) if c.ops.len() > 1 && !c.operands.iter().any(bitwise) => {}
        _ => return,
    }
    let array = checker.slice(&*sub.value);
    if !any_over_expr(
        mask,
        |e| matches!(e,Expr::Compare(c) if c.operands.iter().any(|v|checker.slice(v)==array)),
    ) {
        return;
    }
    let fix = replacement(checker, mask)
        .filter(|_| !has_comment(checker, mask))
        .map(|text| Fix::unsafe_edit(Edit::range_replacement(text, mask.range())));
    checker.report_full(
        &RULE, RULE.severity, sub.range(),
        "Testing the truth of a whole array raises ValueError. Combine parenthesized comparisons with &, | or ~.",
        fix,
    );
}

fn replacement(checker: &Checker<'_>, mask: &Expr) -> Option<String> {
    let single =
        |e: &Expr| matches!(e,Expr::Compare(c) if c.ops.len()==1 && elementwise_comparison(c));
    match mask {
        Expr::BoolOp(b) => {
            let [left, right] = b.values.as_slice() else {
                return None;
            };
            if !single(left) || !single(right) {
                return None;
            }
            let op = if b.op == BoolOp::And { "&" } else { "|" };
            Some(format!(
                "({}) {op} ({})",
                checker.slice(left),
                checker.slice(right)
            ))
        }
        Expr::UnaryOp(u) if single(&u.operand) => {
            Some(format!("~({})", checker.slice(&*u.operand)))
        }
        Expr::Compare(c) if elementwise_comparison(c) => {
            let ([first, second], [left, middle, right]) = (&*c.ops, &*c.operands) else {
                return None;
            };
            if ![left, middle, right]
                .into_iter()
                .all(|e| simple(checker, e))
            {
                return None;
            }
            let (a, b, d) = (
                checker.slice(left),
                checker.slice(middle),
                checker.slice(right),
            );
            Some(format!("({a} {first} {b}) & ({b} {second} {d})"))
        }
        _ => None,
    }
}

fn simple(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(n) => match n.value {
            Number::Int(_) => true,
            Number::Float(_) => !checker.slice(expr).contains(['-', '+', '_']),
            Number::Complex { .. } => false,
        },
        _ => is_dotted_name(expr),
    }
}
