use super::{member, method};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/metric-arguments-swapped",
    name: "metric-arguments-swapped",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass true labels before predictions and scores.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [first, second, ..] = &*call.arguments.args else {
        return;
    };
    if first.is_starred_expr() || second.is_starred_expr() {
        return;
    }
    let Some(metric) = member(checker, &call.func, "metrics") else {
        return;
    };
    let truth = checker.slice(second).to_ascii_lowercase();
    if truth.contains("pred")
        || truth.contains("hat")
        || !(truth == "y"
            || ["true", "test", "val", "actual", "target", "label"]
                .iter()
                .any(|s| truth.contains(s)))
    {
        return;
    }
    let prediction = checker.slice(first).to_ascii_lowercase();
    let predicted =
        prediction.contains("pred") || prediction.contains("yhat") || prediction.contains("y_hat");
    let severity = match metric {
        "precision_score" | "classification_report" | "precision_recall_fscore_support"
            if predicted =>
        {
            Severity::Error
        }
        "roc_auc_score"
        | "average_precision_score"
        | "roc_curve"
        | "precision_recall_curve"
        | "det_curve"
        | "log_loss"
        | "brier_score_loss"
            if second.is_name_expr() && !score_name(&truth) && score(first, &prediction) =>
        {
            Severity::Error
        }
        "recall_score"
        | "fbeta_score"
        | "balanced_accuracy_score"
        | "confusion_matrix"
        | "multilabel_confusion_matrix"
        | "class_likelihood_ratios"
        | "r2_score"
        | "explained_variance_score"
        | "mean_absolute_percentage_error"
        | "mean_poisson_deviance"
        | "mean_gamma_deviance"
        | "d2_absolute_error_score"
        | "d2_pinball_score"
        | "d2_tweedie_score"
        | "roc_auc_score"
        | "average_precision_score"
            if predicted && !score_name(&prediction) =>
        {
            Severity::Warning
        }
        _ => return,
    };
    let fix = (![first, second]
        .iter()
        .any(|e| matches!(e, Expr::Yield(_) | Expr::YieldFrom(_))))
    .then(|| {
        Fix::unsafe_edits(
            Edit::range_replacement(checker.slice(second).into(), first.range()),
            [Edit::range_replacement(
                checker.slice(first).into(),
                second.range(),
            )],
        )
    });
    checker.report_full(
        &RULE,
        severity,
        call.range(),
        format!("{metric} expects true values first and predictions or scores second. Swap the first two arguments."),
        fix,
    );
}

fn score_name(name: &str) -> bool {
    name.contains("prob") || name.contains("score")
}

fn score(expr: &Expr, text: &str) -> bool {
    match expr {
        Expr::Name(_) => score_name(text),
        Expr::Call(c) => matches!(method(c), Some("predict_proba" | "decision_function")),
        Expr::Subscript(s) => matches!(&*s.value,Expr::Call(c) if method(c)==Some("predict_proba")),
        _ => false,
    }
}
