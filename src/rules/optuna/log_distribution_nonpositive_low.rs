use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna/log-distribution-nonpositive-low",
    name: "log-distribution-nonpositive-low",
    pack: Pack::Optuna,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject non-positive `low` bounds on Optuna log-scale suggestions.",
};

const FLOAT_MESSAGE: &str = "suggest_float with log=True requires low > 0, and Optuna raises ValueError at runtime for non-positive low. Use a strictly positive lower bound or drop log=True.";
const INT_MESSAGE: &str = "suggest_int with log=True requires low >= 1, and Optuna raises ValueError at runtime for low <= 0. Raise low to at least 1 or drop log=True.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let (message, replacement) = match attr.attr.as_str() {
        "suggest_float" => (FLOAT_MESSAGE, "1e-4"),
        "suggest_int" => (INT_MESSAGE, "1"),
        _ => return,
    };

    let Some(log_kw) = call.arguments.find_keyword("log") else {
        return;
    };
    if !matches!(log_kw.value, Expr::BooleanLiteral(ref lit) if lit.value) {
        return;
    }

    let Some(low) = find_low_arg(call) else {
        return;
    };
    if !is_nonpositive_number(low) {
        return;
    }

    if checker.indexer().comment_ranges().intersects(low.range()) {
        checker.report(&RULE, call.range(), message);
    } else {
        let edit = Edit::range_replacement(replacement.to_string(), low.range());
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    }
}

fn find_low_arg(call: &ExprCall) -> Option<&Expr> {
    if let Some(kw) = call.arguments.find_keyword("low") {
        return Some(&kw.value);
    }
    let first = call.arguments.args.first()?;
    let second = call.arguments.args.get(1)?;
    if first.is_starred_expr() || second.is_starred_expr() {
        return None;
    }
    Some(second)
}

fn is_nonpositive_number(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(int) => int.as_u64() == Some(0),
            Number::Float(float) => *float <= 0.0,
            Number::Complex { .. } => false,
        },
        Expr::UnaryOp(unary) if unary.op == UnaryOp::USub => {
            !matches!(unary.operand.as_ref(), Expr::UnaryOp(inner) if inner.op == UnaryOp::USub)
        }
        _ => false,
    }
}
