use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::append_argument_edit;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/cv-regression-stratified",
    name: "cv-regression-stratified",
    pack: Pack::Lightgbm,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid stratified LightGBM cross-validation for continuous targets.",
};

const MESSAGE: &str = "lightgbm.cv defaults to stratified=True, which raises ValueError(\"Supported target types are: ('binary', 'multiclass'). Got 'continuous' instead.\") on regression objectives. Pass stratified=False.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.find_argument_value("folds", 3).is_some() {
        return;
    }
    let Some(params) = super::params(call) else {
        return;
    };
    let mut objective = None;
    for item in &params.items {
        let Some(key) = item.key.as_ref().and_then(Expr::as_string_literal_expr) else {
            return;
        };
        match key.value.to_str() {
            "objective" => objective = item.value.as_string_literal_expr(),
            "application" | "app" | "loss" | "objective_type" => return,
            _ => {}
        }
    }
    let Some(objective) = objective else {
        return;
    };
    if !matches!(
        objective.value.to_str(),
        "regression"
            | "regression_l1"
            | "regression_l2"
            | "l1"
            | "l2"
            | "rmse"
            | "mae"
            | "huber"
            | "fair"
            | "poisson"
            | "quantile"
            | "mape"
            | "gamma"
            | "tweedie"
    ) {
        return;
    }
    let edit = if let Some(stratified) = args.find_keyword("stratified") {
        if !matches!(&stratified.value, Expr::BooleanLiteral(value) if value.value) {
            return;
        }
        Some(Edit::range_replacement(
            "False".into(),
            stratified.value.range(),
        ))
    } else {
        append_argument_edit(checker, args, "stratified=False")
    };
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        edit.map(Fix::unsafe_edit),
        Evidence::note(objective.range(), "Regression objective"),
    );
}
