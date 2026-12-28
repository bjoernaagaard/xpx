use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "interpret/ebm-invalid-interactions",
    name: "ebm-invalid-interactions",
    pack: Pack::Interpret,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject invalid `interactions=` values on ExplainableBoosting estimators.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("interactions") else {
        return;
    };
    if !is_invalid_interactions(&kw.value) {
        return;
    }

    let val_text = checker.slice(&kw.value);
    let fix = Fix::unsafe_edit(Edit::range_replacement("0".to_string(), kw.value.range()));
    checker.report_with_fix(
        &RULE,
        call.range(),
        format!(
            "Passing interactions={val_text} to an ExplainableBoosting estimator raises ValueError. Use a non-negative int count (such as 0 or 10), a float fraction in (0, 1.0), a multiplier string ending in \"x\" (such as \"3x\"), or a sequence of feature pairs."
        ),
        fix,
    );
}

fn is_invalid_interactions(expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub,
        Expr::NumberLiteral(num) => matches!(num.value, Number::Float(val) if val >= 1.0),
        Expr::StringLiteral(lit) => !is_valid_multiplier_str(lit.value.to_str()),
        _ => false,
    }
}

fn is_valid_multiplier_str(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(num) = trimmed.strip_suffix(['x', 'X']) else {
        return false;
    };
    match num.split_once('.') {
        Some((whole, frac)) => {
            !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && !frac.is_empty()
                && frac.bytes().all(|b| b.is_ascii_digit())
        }
        None => !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()),
    }
}
