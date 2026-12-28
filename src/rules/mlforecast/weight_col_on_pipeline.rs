use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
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

    if module_enables_metadata_routing(checker) {
        return;
    }

    let has_pipeline = is_mlforecast_with_pipeline(checker, receiver)
        || checker.all_assignments_match(receiver, |rhs| is_mlforecast_with_pipeline(checker, rhs));
    if !has_pipeline {
        return;
    }

    checker.report(
        &RULE,
        call.range(),
        "MLForecast passes weight_col as fit(..., sample_weight=...), which raises ValueError on a scikit-learn Pipeline unless metadata routing is enabled and each step declares set_fit_request(sample_weight=...).",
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
        .args
        .iter()
        .chain(ctor.arguments.keywords.iter().map(|kw| &kw.value))
        .any(|arg| contains_sklearn_pipeline(checker, arg))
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
        Expr::Call(call) => call
            .arguments
            .args
            .iter()
            .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
            .any(|arg| contains_sklearn_pipeline(checker, arg)),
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

fn module_enables_metadata_routing(checker: &Checker<'_>) -> bool {
    any_over_body(checker.module_body(), |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        call.arguments
            .find_keyword("enable_metadata_routing")
            .is_some_and(|kw| !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
    })
}
