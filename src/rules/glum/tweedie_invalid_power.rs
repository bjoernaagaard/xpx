use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "glum/tweedie-invalid-power",
    name: "tweedie-invalid-power",
    pack: Pack::Glum,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject Tweedie variance power strictly between 0 and 1.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(power_expr) = call.arguments.find_argument_value("power", 0) else {
        return;
    };
    let Expr::NumberLiteral(num) = power_expr else {
        return;
    };
    let Number::Float(val) = num.value else {
        return;
    };
    if !(val > 0.0 && val < 1.0) {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "1.5".to_string(),
        power_expr.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "No Tweedie distribution exists for 0 < power < 1, and glum raises ValueError. Use power <= 0 (normal is 0), power == 1 (Poisson), 1 < power < 2 (compound Poisson-Gamma), or power >= 2.",
        fix,
    );
}
