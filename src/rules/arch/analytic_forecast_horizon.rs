use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{
    expected_to_raise, has_keyword_unpacking, int_value, is_arch_model_result, is_option,
    is_other_power, keyword_value, set_keyword,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/analytic-forecast-horizon",
    name: "analytic-forecast-horizon",
    pack: Pack::Arch,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Give `arch` models without an analytic formula a simulation or bootstrap forecast.",
};

const FORECAST_MESSAGE: &str = "This model has no analytic forecast beyond one step, and forecast raises ValueError, \"Analytic forecasts not available for horizon > 1\". Pass method=\"simulation\" or method=\"bootstrap\".";
const HEDGEHOG_MESSAGE: &str = "This model has no analytic forecast beyond one step, and hedgehog_plot forecasts 10 steps with method=\"analytic\" unless the call says otherwise, so it raises ValueError, \"Analytic forecasts not available for horizon > 1\". Pass method=\"simulation\" or method=\"bootstrap\".";

pub fn check_forecast<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if keyword_value(call, "horizon").is_some_and(is_multi_step) {
        check(checker, call, receiver, FORECAST_MESSAGE);
    }
}

pub fn check_hedgehog_plot<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if call.arguments.args.is_empty() && keyword_value(call, "horizon").is_none_or(is_multi_step) {
        check(checker, call, receiver, HEDGEHOG_MESSAGE);
    }
}

fn is_multi_step(horizon: &Expr) -> bool {
    int_value(horizon).is_some_and(|horizon| horizon > 1)
}

pub fn check<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    receiver: &'a Expr,
    message: &'static str,
) {
    if !checker.is_rule_enabled(&RULE)
        || has_keyword_unpacking(&call.arguments)
        || keyword_value(call, "method").is_some_and(|method| !is_option(method, &["analytic"]))
        || !is_arch_model_result(checker, receiver, has_no_analytic_forecast)
        || expected_to_raise(checker)
    {
        return;
    }
    let fix = set_keyword(checker, &call.arguments, "method", "\"simulation\"");
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        message,
        fix.map(Fix::unsafe_edit),
    );
}

/// Returns `true` if an `arch_model` call builds a model that is not one of squared returns.
fn has_no_analytic_forecast(model: &ExprCall) -> bool {
    if has_keyword_unpacking(&model.arguments)
        || model.arguments.args.iter().any(Expr::is_starred_expr)
    {
        return false;
    }
    let vol = model.arguments.find_argument_value("vol", 4);
    let power = model.arguments.find_argument_value("power", 8);
    vol.is_some_and(|vol| is_option(vol, &["egarch", "aparch", "fiaparch"]))
        || (power.is_some_and(is_other_power)
            && vol.is_none_or(|vol| is_option(vol, &["garch", "figarch"])))
}
