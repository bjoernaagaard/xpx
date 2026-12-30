use super::member;
use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/leave-one-out-score",
    name: "leave-one-out-score",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid scores that require multiple rows in a leave-one-out fold.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Call(cv)) = call.arguments.find_keyword("cv").map(|k| &k.value) else {
        return;
    };
    if !cv.arguments.is_empty()
        || member(checker, &cv.func, "model_selection") != Some("LeaveOneOut")
        || !(matches!(
            member(checker, &call.func, "model_selection"),
            Some(
                "cross_val_score"
                    | "cross_validate"
                    | "GridSearchCV"
                    | "RandomizedSearchCV"
                    | "validation_curve"
                    | "learning_curve"
                    | "permutation_test_score"
            )
        ) || member(checker, &call.func, "feature_selection") == Some("RFECV"))
    {
        return;
    }
    let fix = if let Some(scoring) = call.arguments.find_keyword("scoring") {
        let Expr::StringLiteral(s) = &scoring.value else {
            return;
        };
        let metric = s.value.to_str();
        if metric != "r2"
            && !metric
                .strip_prefix("roc_auc")
                .is_some_and(|suffix| suffix.chars().all(|c| c.is_alphanumeric() || c == '_'))
        {
            return;
        }
        None
    } else {
        if has_keyword_unpacking(&call.arguments)
            || !matches!(call.arguments.find_positional(0),Some(Expr::Call(c)) if regressor(checker,c))
        {
            return;
        }
        append_keyword(
            checker,
            &call.arguments,
            r#"scoring="neg_mean_squared_error""#,
        )
        .map(Fix::unsafe_edit)
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "LeaveOneOut tests one row per fold. R² and ROC AUC need multiple rows. Score the combined cross_val_predict results or use KFold.",
        fix,
    );
}

fn regressor(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Some(path) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let [
        root @ ("sklearn" | "lightgbm" | "xgboost" | "catboost"),
        ..,
        name,
    ] = path.segments()
    else {
        return false;
    };
    checker.resolves_unambiguously_to_module(&call.func, root)
        && (name.ends_with("Regressor")
            || matches!(
                *name,
                "LinearRegression"
                    | "Ridge"
                    | "RidgeCV"
                    | "Lasso"
                    | "LassoCV"
                    | "ElasticNet"
                    | "ElasticNetCV"
                    | "Lars"
                    | "LassoLars"
                    | "BayesianRidge"
                    | "ARDRegression"
                    | "SVR"
                    | "LinearSVR"
                    | "NuSVR"
                    | "KernelRidge"
                    | "PLSRegression"
                    | "IsotonicRegression"
            ))
}
