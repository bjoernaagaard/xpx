use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "interpret/ebm-invalid-monotonize-args",
    name: "ebm-invalid-monotonize-args",
    pack: Pack::Interpret,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject invalid `increasing=` or out-of-range `passthrough=` arguments in EBM `monotonize()`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(inc_kw) = call.arguments.find_keyword("increasing")
        && is_invalid_increasing(&inc_kw.value)
    {
        let val_text = checker.slice(&inc_kw.value);
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "\"auto\"".to_string(),
            inc_kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            call.range(),
            format!(
                "Invalid EBM monotonize() increasing={val_text} raises ValueError. Pass increasing=\"auto\", True, False, or None."
            ),
            fix,
        );
    }

    if let Some(pt_kw) = call.arguments.find_keyword("passthrough")
        && is_invalid_passthrough(&pt_kw.value)
    {
        let val_text = checker.slice(&pt_kw.value);
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "0.0".to_string(),
            pt_kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            call.range(),
            format!(
                "EBM monotonize() passthrough={val_text} is outside [0.0, 1.0] and raises ValueError. Pass a float between 0.0 and 1.0 inclusive."
            ),
            fix,
        );
    }
}

fn is_invalid_increasing(expr: &Expr) -> bool {
    match expr {
        Expr::StringLiteral(lit) => lit.value.to_str() != "auto",
        Expr::UnaryOp(unary) => matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub | UnaryOp::Invert),
        Expr::NumberLiteral(num) => {
            matches!(&num.value, Number::Int(int) if !matches!(int.as_u64(), Some(0 | 1)))
        }
        _ => false,
    }
}

fn is_invalid_passthrough(expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub,
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(int) => int.as_u64().is_none_or(|v| v >= 2),
            Number::Float(val) => *val > 1.0,
            Number::Complex { .. } => false,
        },
        _ => false,
    }
}
