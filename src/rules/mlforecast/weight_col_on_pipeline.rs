use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::mlforecast::mlforecast_callable;

pub static RULE: RuleMeta = RuleMeta {
    id: "mlforecast/weight-col-on-pipeline",
    name: "weight-col-on-pipeline",
    pack: Pack::Mlforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "MLForecast weight_col fails on scikit-learn Pipelines without metadata routing.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(weight_kw) = call.arguments.find_keyword("weight_col") else {
        return;
    };
    if matches!(weight_kw.value, Expr::NoneLiteral(_)) {
        return;
    }

    let has_pipeline = is_mlforecast_with_pipeline(checker, receiver)
        || checker.all_assignments_match(receiver, |rhs| is_mlforecast_with_pipeline(checker, rhs));
    if !has_pipeline || checker.enables_sklearn_metadata_routing() {
        return;
    }

    let message = "MLForecast passes weight_col as fit(..., sample_weight=...), which raises ValueError on a scikit-learn Pipeline unless metadata routing is enabled and each step declares set_fit_request(sample_weight=...).";
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        None,
        Evidence::note(
            checker.receiver_origin(receiver),
            "MLForecast models include a scikit-learn pipeline",
        ),
    );
}

fn is_mlforecast_with_pipeline<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(ctor) = expr else {
        return false;
    };
    if mlforecast_callable(checker, &ctor.func) != Some("MLForecast") {
        return false;
    }
    ctor.arguments
        .find_argument_value("models", 0)
        .is_some_and(|models| contains_sklearn_pipeline(checker, models))
}

fn contains_sklearn_pipeline<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if is_sklearn_pipeline_call(checker, expr) {
        return true;
    }
    match expr {
        Expr::Name(_) => {
            checker.all_assignments_match(expr, |rhs| is_sklearn_pipeline_call(checker, rhs))
        }
        Expr::List(list) => list
            .elts
            .iter()
            .any(|e| contains_sklearn_pipeline(checker, e)),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .any(|e| contains_sklearn_pipeline(checker, e)),
        Expr::Dict(dict) => dict
            .iter_values()
            .any(|v| contains_sklearn_pipeline(checker, v)),
        _ => false,
    }
}

fn is_sklearn_pipeline_call(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    if !checker.resolves_unambiguously_to_module(&call.func, "sklearn") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|q| matches!(q.segments(), ["sklearn", .., "Pipeline" | "make_pipeline"]))
}
