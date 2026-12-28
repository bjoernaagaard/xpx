use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::model_diagnostics::positional_arg;

pub static RULE: RuleMeta = RuleMeta {
    id: "model_diagnostics/diagnostics-on-training-rows",
    name: "diagnostics-on-training-rows",
    pack: Pack::ModelDiagnostics,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Warn when `model_diagnostics` functions are evaluated on training rows.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, func_name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    match func_name {
        "decompose"
        | "plot_murphy_diagram"
        | "compute_bias"
        | "plot_bias"
        | "plot_reliability_diagram"
        | "compute_marginal"
        | "plot_marginal" => {
            let y_expr = call
                .arguments
                .find_keyword("y_obs")
                .map(|kw| &kw.value)
                .or_else(|| positional_arg(&call.arguments, 0));
            let Some(y_name) = y_expr.and_then(training_identifier_name) else {
                return;
            };
            let message = format!(
                "Evaluating model_diagnostics on training rows ({y_name}) measures in-sample fit rather than out-of-sample calibration, miscalibration, or importance. Evaluate on held-out validation or out-of-fold rows instead."
            );
            checker.report(&RULE, call.range(), message);
        }
        "compute_permutation_importance" | "plot_permutation_importance" => {
            let candidates = [
                call.arguments.find_keyword("X").map(|kw| &kw.value),
                call.arguments.find_keyword("y").map(|kw| &kw.value),
                positional_arg(&call.arguments, 1),
            ];
            let Some(x_name) = candidates
                .into_iter()
                .flatten()
                .find_map(training_identifier_name)
            else {
                return;
            };
            let message = format!(
                "Computing model_diagnostics permutation importance on training rows ({x_name}) measures in-sample loss change rather than held-out predictive value. Pass held-out validation rows instead."
            );
            checker.report(&RULE, call.range(), message);
        }
        _ => {}
    }
}

fn training_identifier_name(expr: &Expr) -> Option<&str> {
    let Expr::Name(name) = expr else {
        return None;
    };
    let ident = name.id.as_str();
    is_training_identifier(ident).then_some(ident)
}

fn is_training_identifier(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if ["val", "hold", "test", "eval", "out", "cal", "oof"]
        .iter()
        .any(|excluded| lower.contains(excluded))
    {
        return false;
    }
    if lower.contains("training") {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|part| matches!(part, "train" | "trn" | "tr" | "fit"))
}
