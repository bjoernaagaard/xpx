use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::positional_arg;

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/scalar-loss-function",
    name: "scalar-loss-function",
    pack: Pack::Fippy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject aggregate scalar metrics passed as fippy.Explainer loss.",
};

const MESSAGE: &str = "fippy.Explainer requires an observation-wise loss returning shape (n_obs,), not an aggregate scalar metric. Use fippy.losses.absolute_error, fippy.losses.squared_error, or a per-observation loss function.";

const SCALAR_METRICS: &[&str] = &[
    "mean_squared_error",
    "mean_absolute_error",
    "root_mean_squared_error",
    "mean_absolute_percentage_error",
    "r2_score",
    "log_loss",
    "accuracy_score",
    "f1_score",
    "roc_auc_score",
    "mean_pinball_loss",
];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let loss_expr = call
        .arguments
        .find_keyword("loss")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 2));
    let Some(loss_expr) = loss_expr else {
        return;
    };
    let Some(metric) = metric_name(loss_expr) else {
        return;
    };
    if !SCALAR_METRICS.contains(&metric) {
        return;
    }

    let replacement = match metric {
        "mean_squared_error" => Some("fippy.losses.squared_error"),
        "mean_absolute_error" => Some("fippy.losses.absolute_error"),
        _ => None,
    };

    if let Some(replacement) = replacement
        && can_use_fippy_module(checker)
    {
        let value_edit = Edit::range_replacement(replacement.to_string(), loss_expr.range());
        let fix = match ensure_import(checker, "fippy", None) {
            Some(import_edit) => Fix::unsafe_edits(value_edit, [import_edit]),
            None => Fix::unsafe_edit(value_edit),
        };
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn can_use_fippy_module(checker: &Checker<'_>) -> bool {
    let Some(bid) = checker.semantic().lookup_symbol("fippy").binding_id() else {
        return true;
    };
    checker
        .semantic()
        .binding(bid)
        .as_any_import()
        .is_some_and(|imp| imp.qualified_name().segments() == ["fippy"])
}

fn metric_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}
