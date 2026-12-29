use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-factor-model-class",
    name: "skfolio-factor-model-class",
    pack: Pack::Skfolio,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a factor estimator and pass its factor matrix as keyword metadata.",
};

#[cfg(feature = "typed")]
use super::typed::{
    diagnostic, evidence, guarded, has_layout, import_fix, keyword, origin, skfolio,
};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall, token::parenthesized_range};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(prior) = call.arguments.find_keyword("prior_estimator") else {
        return;
    };
    let Some(container) = prior.value.as_call_expr() else {
        return;
    };
    if skfolio(checker, &container.func) != Some("FactorModel")
        || skfolio(checker, &call.func).is_none()
        || guarded(checker, call)
    {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        prior.range(),
        "FactorModel is a fitted skfolio container with 13 required inputs. Use TimeSeriesFactorModel as the prior estimator.",
        &container.func,
    );
    report.evidence.push(evidence(checker, &call.func));
    if container.arguments.is_empty() {
        report.fix = import_fix(
            checker,
            "skfolio.prior",
            "TimeSeriesFactorModel",
            Edit::range_replacement("TimeSeriesFactorModel".into(), container.func.range()),
        );
    }
    checker.emit(report);
}

#[cfg(feature = "typed")]
pub fn check_fit<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    let args = &call.arguments;
    let Some(factors) = args.find_positional(1) else {
        return;
    };
    if args.find_keyword("factors").is_some()
        || args.keywords.iter().any(|k| k.arg.is_none())
        || guarded(checker, call)
    {
        return;
    }
    let Some(constructor) = origin(checker, model) else {
        return;
    };
    let mut report = match skfolio(checker, &constructor.func) {
        Some("TimeSeriesFactorModel") => diagnostic(
            checker,
            &RULE,
            call.range(),
            "TimeSeriesFactorModel.fit raises TypeError when the factor matrix is only positional. Pass it as factors=.",
            &constructor.func,
        ),
        Some(name)
            if super::SKFOLIO_OPTIMIZERS.contains(&name) && !factors.is_none_literal_expr() =>
        {
            let Some(prior) =
                keyword(constructor, "prior_estimator").and_then(|value| origin(checker, value))
            else {
                return;
            };
            if skfolio(checker, &prior.func) != Some("TimeSeriesFactorModel") {
                return;
            }
            let mut report = diagnostic(
                checker,
                &RULE,
                call.range(),
                "A skfolio optimizer with this time-series factor prior needs factors as keyword metadata. A positional factor matrix leaves the required factors argument unset.",
                &constructor.func,
            );
            report.evidence.push(evidence(checker, &prior.func));
            report
        }
        _ => return,
    };
    if args.len() == 2 && !has_layout(checker, args.range()) {
        let range = parenthesized_range(factors.into(), args.into(), checker.tokens())
            .unwrap_or(factors.range());
        let edit = if factors.is_named_expr() && range == factors.range() {
            Edit::range_replacement(format!("factors=({})", checker.slice(factors)), range)
        } else {
            Edit::insertion("factors=".into(), range.start())
        };
        report.fix = Some(Fix::unsafe_edit(edit));
    }
    checker.emit(report);
}
