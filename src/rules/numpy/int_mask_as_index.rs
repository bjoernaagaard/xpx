use super::{numpy_attr, one_arg, same, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, Operator, UnaryOp, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/int-mask-as-index",
    name: "int-mask-as-index",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep boolean masks boolean when indexing or negating them.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let (operand, array) = match expr {
        Expr::Subscript(s) => (&*s.slice, Some(&*s.value)),
        Expr::UnaryOp(u) if u.op == UnaryOp::Invert => (&*u.operand, None),
        _ => return,
    };
    let Expr::Call(call) = operand else { return };
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    if attr.attr.as_str() != "astype"
        || !one_arg(call).is_some_and(|ty| integer_type(checker, ty))
        || !boolean(checker, &attr.value)
    {
        return;
    }
    if let Some(array) = array {
        if !any_over_expr(&attr.value, |e| same(e, array)) {
            return;
        }
        let fix = unsafe_replacement(checker, operand, checker.slice(&*attr.value).to_owned());
        checker.report_full(
            &RULE,
            RULE.severity,
            expr.range(),
            "An integer mask repeatedly selects positions 0 and 1. Index with the boolean mask directly.",
            fix,
        );
    } else {
        checker.report(
            &RULE,
            expr.range(),
            "Inverting integers 0 and 1 produces -1 and -2. Invert the boolean mask before converting to integers.",
        );
    }
}

fn boolean(checker: &Checker<'_>, e: &Expr) -> bool {
    match e {
        Expr::Compare(_) => true,
        Expr::BinOp(b) => matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor),
        Expr::UnaryOp(u) => u.op == UnaryOp::Invert,
        Expr::Call(c) => numpy_attr(checker, &c.func).is_some_and(|a| {
            matches!(
                a.attr.as_str(),
                "isnan"
                    | "isfinite"
                    | "isinf"
                    | "isin"
                    | "isclose"
                    | "logical_and"
                    | "logical_or"
                    | "logical_not"
                    | "logical_xor"
            )
        }),
        _ => false,
    }
}

fn integer_type(checker: &Checker<'_>, ty: &Expr) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match ty {
        Expr::Name(_) => checker.semantic().match_builtin_expr(ty, "int"),
        Expr::StringLiteral(s) => s.value.to_str().strip_prefix("int").is_some_and(digits),
        _ => numpy_attr(checker, ty).is_some_and(|a| {
            let name = a.attr.as_str();
            matches!(name, "int_" | "intp" | "int8" | "int16" | "int32" | "int64")
                || name
                    .strip_prefix("uint")
                    .is_some_and(|s| !s.is_empty() && digits(s))
        }),
    }
}
