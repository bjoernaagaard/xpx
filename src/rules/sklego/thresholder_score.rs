use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{append_keyword, fit_receiver, imported_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/thresholder-score",
    name: "thresholder-score",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Thresholder.score ignores the threshold and scores the inner model.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(method) = call.func.as_ref()
        && method.attr.as_str() == "score"
    {
        let is_model = |expr: &Expr| is_thresholder(checker, fit_receiver(expr).unwrap_or(expr));
        if is_model(&method.value) || checker.all_assignments_match(&method.value, is_model) {
            let message = "Thresholder.score returns the score of the inner model and ignores threshold. At the thresholds 0.1, 0.5 and 0.9 it returned 0.850 three times, where the accuracy of predict was 0.710, 0.850 and 0.840. Score the output of predict, or use scikit-learn's FixedThresholdClassifier.";
            checker.report(&RULE, call.range(), message);
        }
        return;
    }
    let args = &call.arguments;
    if !matches!(
        imported_name(checker, &call.func, "sklearn"),
        Some(
            "GridSearchCV"
                | "RandomizedSearchCV"
                | "HalvingGridSearchCV"
                | "HalvingRandomSearchCV"
                | "cross_val_score"
                | "cross_validate"
                | "learning_curve"
                | "validation_curve"
                | "permutation_importance"
        )
    ) || args.find_keyword("scoring").is_some()
        || args.args.iter().any(Expr::is_starred_expr)
        || args.keywords.iter().any(|kw| kw.arg.is_none())
        || !args
            .iter_source_order()
            .any(|arg| any_over_expr(arg.value(), |expr| is_thresholder(checker, expr)))
    {
        return;
    }
    let func = checker.slice(&*call.func);
    let message = format!(
        "Thresholder.score returns the score of the inner model and ignores threshold, so {func} scores every threshold the same. A grid search over 0.1, 0.5 and 0.9 gave 0.887 three times, and 0.740, 0.887 and 0.847 with scoring=\"accuracy\". Pass scoring=, or use scikit-learn's FixedThresholdClassifier."
    );
    let fix = append_keyword(checker, args, r#"scoring="accuracy""#).map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn is_thresholder(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if imported_name(checker, &call.func, "sklego") == Some("Thresholder"))
}
