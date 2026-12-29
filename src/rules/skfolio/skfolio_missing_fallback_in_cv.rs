use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-missing-fallback-in-cv",
    name: "skfolio-missing-fallback-in-cv",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose how convex optimizers handle failed cross-validation folds.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, evidence, keyword, member, origin, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::Fix;
#[cfg(feature = "typed")]
use ruff_python_ast::{ArgOrKeyword, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(model) = call.arguments.find_argument_value("estimator", 0) else {
        return;
    };
    let Some(constructor) = origin(checker, model) else {
        return;
    };
    let fallback = keyword(constructor, "fallback");
    if fallback.is_some_and(|value| !value.is_none_literal_expr())
        || boolean(constructor, "raise_on_failure") == Some(false)
        || constructor
            .arguments
            .iter_source_order()
            .any(ArgOrKeyword::is_variadic)
        || !matches!(
            skfolio(checker, &constructor.func),
            Some(
                "MeanRisk"
                    | "RiskBudgeting"
                    | "MaximumDiversification"
                    | "BenchmarkTracker"
                    | "DistributionallyRobustCVaR"
            )
        )
        || (skfolio(checker, &call.func).is_none()
            && member(checker, &call.func, "sklearn").is_none())
    {
        return;
    }
    let range = if model.is_call_expr() {
        model.range()
    } else {
        call.range()
    };
    let mut report = diagnostic(
        checker,
        &RULE,
        range,
        "Consider a fallback for skfolio cross-validation when a fold may be infeasible. Supply fallback= or handle failed predictions with raise_on_failure=False.",
        &constructor.func,
    );
    report.evidence.push(evidence(checker, &call.func));
    if model.is_call_expr() && checker.can_insert_quoted_string() {
        report.fix = super::set_option(
            checker,
            constructor,
            fallback,
            "fallback",
            r#""previous_weights""#,
        )
        .map(Fix::unsafe_edit);
    }
    checker.emit(report);
}
