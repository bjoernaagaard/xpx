use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::optuna_integration::{has_keyword_unpacking, set_keyword};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/lightgbm-tuner-cv-regression-stratified",
    name: "lightgbm-tuner-cv-regression-stratified",
    pack: Pack::OptunaIntegration,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require stratified=False or explicit folds= on LightGBMTunerCV with regression objectives.",
};

const MESSAGE: &str = "LightGBMTunerCV defaults to stratified=True, which fails on regression objectives because LightGBM tries to stratify continuous targets. Pass stratified=False or an explicit folds= splitter.";

const REGRESSION_OBJECTIVES: &[&str] = &[
    "regression",
    "regression_l1",
    "regression_l2",
    "l1",
    "l2",
    "rmse",
    "mae",
    "huber",
    "fair",
    "poisson",
    "quantile",
    "mape",
    "gamma",
    "tweedie",
];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let params_expr = call
        .arguments
        .find_keyword("params")
        .map(|kw| &kw.value)
        .or_else(|| {
            call.arguments
                .args
                .first()
                .filter(|arg| !arg.is_starred_expr())
        });
    let Some(Expr::Dict(dict)) = params_expr else {
        return;
    };
    if !has_regression_objective(dict) {
        return;
    }

    if has_keyword_unpacking(&call.arguments)
        || call.arguments.find_keyword("folds").is_some()
        || call
            .arguments
            .find_keyword("stratified")
            .is_some_and(|kw| matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
    {
        return;
    }

    if let Some(edit) = set_keyword(checker, &call.arguments, "stratified", "False") {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn has_regression_objective(dict: &ruff_python_ast::ExprDict) -> bool {
    dict.items.iter().any(|item| {
        matches!(
            (&item.key, &item.value),
            (Some(Expr::StringLiteral(key)), Expr::StringLiteral(val))
                if key.value.to_str() == "objective"
                    && REGRESSION_OBJECTIVES.contains(&val.value.to_str())
        )
    })
}
