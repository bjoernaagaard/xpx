use super::{curve_kwargs, member, plot_arg, rename};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, StmtImportFrom};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/deprecated-metric-api",
    name: "deprecated-metric-api",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Update deprecated metric and display arguments and imports.",
};

pub fn check_import(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    if import.level == 0
        && import.module.as_deref() == Some("sklearn.metrics.cluster")
        && import.names.iter().any(|a| a.name.as_str() == "entropy")
    {
        checker.report(RULE.since("1.8"), import.range(),
            "sklearn.metrics.cluster.entropy is deprecated since 1.8 and removed in 1.10. Call scipy.stats.entropy on the class counts from np.unique(labels, return_counts=True)[1].");
    }
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    match member(checker, &call.func, "metrics") {
        Some("log_loss" | "d2_log_loss_score") => {
            if let Some(kw) = call.arguments.find_keyword("y_pred") {
                let fix = rename(call, kw, "y_proba", Some(1));
                checker.report_full(
                    RULE.since("1.9").replacement(&[1, 9]),
                    RULE.severity,
                    kw.range(),
                    "Scikit-learn 1.9 renamed y_pred to y_proba for log loss. The old name goes away in 1.11.",
                    fix,
                );
            }
            return;
        }
        Some("PrecisionRecallDisplay") => {
            if let Some(kw) = call.arguments.find_keyword("estimator_name")
                && call.arguments.find_keyword("name").is_none()
            {
                let fix = rename(call, kw, "name", None);
                checker.report_full(
                    RULE.since("1.8").replacement(&[1, 8]),
                    RULE.severity,
                    kw.range(),
                    "PrecisionRecallDisplay renamed estimator_name to name in 1.8. The old name goes away in 1.10.",
                    fix,
                );
            }
            return;
        }
        _ => {}
    }
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let display = match (method.attr.as_str(), &*method.value) {
        ("from_predictions" | "from_estimator", class) => member(checker, class, "metrics"),
        ("plot", Expr::Call(ctor)) => member(checker, &ctor.func, "metrics"),
        _ => return,
    };
    if method.attr.as_str() == "from_predictions"
        && matches!(display, Some("PrecisionRecallDisplay" | "DetCurveDisplay"))
        && let Some(kw) = call.arguments.find_keyword("y_pred")
    {
        let fix = rename(call, kw, "y_score", Some(1));
        checker.report_full(
            RULE.since("1.8").replacement(&[1, 8]),
            RULE.severity,
            call.range(),
            "from_predictions renamed y_pred to y_score in 1.8. The old name goes away in 1.10.",
            fix,
        );
    }
    if display == Some("PrecisionRecallDisplay") && call.arguments.keywords.iter().any(plot_arg) {
        let fix = curve_kwargs(checker, call, plot_arg, true);
        checker.report_full(
            RULE.since("1.9").replacement(&[1, 9]),
            RULE.severity,
            call.range(),
            "Since 1.9, pass matplotlib arguments in curve_kwargs. Scikit-learn 1.11 stops accepting them directly.",
            fix,
        );
    }
}
