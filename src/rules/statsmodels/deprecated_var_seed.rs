use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;
use crate::rules::statsmodels::{StatsmodelsCallee, statsmodels_callee};

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/deprecated-var-seed",
    name: "deprecated-var-seed",
    pack: Pack::Statsmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Statsmodels 0.15 deprecated seed on VAR results; pass rng instead.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) || !lists_every_argument(&call.arguments) {
        return;
    }

    if call.arguments.find_keyword("rng").is_some() {
        return;
    }
    let Some(seed_kw) = call.arguments.find_keyword("seed") else {
        return;
    };

    let max_positional = match attr.attr.as_str() {
        "simulate_var" => 3,
        "irf_errband_mc" => 5,
        _ => return,
    };
    if call.arguments.args.len() >= max_positional {
        return;
    }

    let receiver = &attr.value;
    let is_var_res = is_var_fit_result(checker, receiver)
        || checker.all_assignments_match(receiver, |rhs| is_var_fit_result(checker, rhs));
    if !is_var_res {
        return;
    }

    let message = "Statsmodels 0.15 deprecated seed on VAR results. Pass the same value as rng.";
    let Some(arg_id) = &seed_kw.arg else {
        return;
    };
    let fix = Fix::unsafe_edit(Edit::range_replacement("rng".to_string(), arg_id.range()));
    checker.report_fact(
        &RULE,
        seed_kw.range(),
        message,
        Some(fix),
        Evidence::note(
            checker.receiver_origin(receiver),
            "Receiver originates from a statsmodels VAR fit",
        ),
    );
}

fn is_var_fit_result<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(fit_call) = expr else {
        return false;
    };
    let Expr::Attribute(fit_attr) = fit_call.func.as_ref() else {
        return false;
    };
    if fit_attr.attr.as_str() != "fit" {
        return false;
    }
    let model = &fit_attr.value;
    is_var_model(checker, model)
        || checker.all_assignments_match(model, |rhs| is_var_model(checker, rhs))
}

fn is_var_model<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    matches!(
        statsmodels_callee(checker, &call.func),
        Some(StatsmodelsCallee::Function("VAR"))
    )
}
