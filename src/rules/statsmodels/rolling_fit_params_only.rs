use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::statsmodels::{StatsmodelsCallee, statsmodels_callee};

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/rolling-fit-params-only",
    name: "rolling-fit-params-only",
    pack: Pack::Statsmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass params_only=True to RollingOLS/RollingWLS fit() when only reading params.",
};

pub fn check<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) || !attr.ctx.is_load() {
        return;
    }

    let Expr::Call(fit_call) = attr.value.as_ref() else {
        return;
    };
    if !fit_call.arguments.is_empty() {
        return;
    }
    let Expr::Attribute(fit_attr) = fit_call.func.as_ref() else {
        return;
    };
    if fit_attr.attr.as_str() != "fit" {
        return;
    }

    let model = &fit_attr.value;
    let is_rolling = is_rolling_model(checker, model)
        || checker.all_assignments_match(model, |rhs| is_rolling_model(checker, rhs));
    if !is_rolling {
        return;
    }

    let args_range = fit_call.arguments.range();
    let message = "This statsmodels rolling fit only reads params. Pass params_only=True to skip computing inference statistics.";
    let fix = (!checker.indexer().comment_ranges().intersects(args_range)).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            "(params_only=True)".to_string(),
            args_range,
        ))
    });
    checker.report_fact(
        &RULE,
        args_range,
        message,
        fix,
        Evidence::note(
            checker.receiver_origin(model),
            "Receiver originates from RollingOLS or RollingWLS",
        ),
    );
}

fn is_rolling_model<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    matches!(
        statsmodels_callee(checker, &call.func),
        Some(
            StatsmodelsCallee::Function("RollingOLS" | "RollingWLS")
                | StatsmodelsCallee::FromFormula("RollingOLS" | "RollingWLS")
        )
    )
}
