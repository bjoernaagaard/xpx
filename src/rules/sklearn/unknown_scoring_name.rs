use super::member;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/unknown-scoring-name",
    name: "unknown-scoring-name",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose a registered scikit-learn scorer name.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(scoring) = call.arguments.find_keyword("scoring")
        && takes_scoring(checker, &call.func)
    {
        let values = match &scoring.value {
            Expr::Tuple(t) => t.elts.as_slice(),
            Expr::List(l) => l.elts.as_slice(),
            value => std::slice::from_ref(value),
        };
        for value in values {
            check_name(checker, value);
        }
    } else if let Some(value @ Expr::StringLiteral(_)) = call.arguments.find_positional(0)
        && member(checker, &call.func, "metrics") == Some("get_scorer")
    {
        check_name(checker, value);
    }
}

fn takes_scoring(checker: &Checker<'_>, func: &Expr) -> bool {
    let Some(name) = checker.semantic().resolve_qualified_name(func) else {
        return false;
    };
    match name.segments() {
        [
            "sklearn",
            "model_selection",
            "GridSearchCV"
            | "RandomizedSearchCV"
            | "HalvingGridSearchCV"
            | "HalvingRandomSearchCV"
            | "cross_val_score"
            | "cross_validate"
            | "learning_curve"
            | "validation_curve"
            | "TunedThresholdClassifierCV",
        ]
        | ["sklearn", "inspection", "permutation_importance"]
        | [
            "sklearn",
            "feature_selection",
            "RFECV" | "SequentialFeatureSelector",
        ]
        | ["sklearn", "metrics", "check_scoring"]
        | ["sklearn", "linear_model", "LogisticRegressionCV"] => {
            checker.resolves_unambiguously_to_module(func, "sklearn")
        }
        ["skopt", "BayesSearchCV"] | ["skopt", "searchcv", "BayesSearchCV"] => {
            checker.resolves_unambiguously_to_module(func, "skopt")
        }
        _ => false,
    }
}

fn check_name(checker: &mut Checker<'_>, value: &Expr) {
    let Some(literal) = value
        .as_string_literal_expr()
        .and_then(|s| s.as_single_part_string())
    else {
        return;
    };
    let name = literal.as_str();
    if literal.flags.prefix().is_raw() || name.contains(['{', '%']) || known(name) {
        return;
    }
    let fix = replacement(name)
        .map(|new| Fix::unsafe_edit(Edit::range_replacement(new, literal.content_range())));
    checker.report_full(&RULE,RULE.severity,value.range(),format!("{name:?} is not a scorer name. Choose one from sklearn.metrics.get_scorer_names(). Loss names start with neg_."),fix);
}

fn replacement(name: &str) -> Option<String> {
    match name {
        "brier_score"
        | "log_loss"
        | "max_error"
        | "mean_absolute_error"
        | "mean_absolute_percentage_error"
        | "mean_gamma_deviance"
        | "mean_poisson_deviance"
        | "mean_squared_error"
        | "mean_squared_log_error"
        | "median_absolute_error"
        | "negative_likelihood_ratio"
        | "root_mean_squared_error"
        | "root_mean_squared_log_error" => Some(format!("neg_{name}")),
        "brier_score_loss" => Some("neg_brier_score".into()),
        "accuracy_score"
        | "average_precision_score"
        | "balanced_accuracy_score"
        | "explained_variance_score"
        | "f1_score"
        | "jaccard_score"
        | "precision_score"
        | "r2_score"
        | "recall_score"
        | "roc_auc_score"
        | "top_k_accuracy_score" => Some(name.strip_suffix("_score")?.into()),
        _ => None,
    }
}

// Scorer registry in the scikit-learn 1.9.1 specification.
fn known(name: &str) -> bool {
    matches!(
        name,
        "accuracy"
            | "adjusted_mutual_info_score"
            | "adjusted_rand_score"
            | "average_precision"
            | "balanced_accuracy"
            | "completeness_score"
            | "d2_absolute_error_score"
            | "d2_brier_score"
            | "d2_log_loss_score"
            | "explained_variance"
            | "f1"
            | "f1_macro"
            | "f1_micro"
            | "f1_samples"
            | "f1_weighted"
            | "fowlkes_mallows_score"
            | "homogeneity_score"
            | "jaccard"
            | "jaccard_macro"
            | "jaccard_micro"
            | "jaccard_samples"
            | "jaccard_weighted"
            | "matthews_corrcoef"
            | "mutual_info_score"
            | "neg_brier_score"
            | "neg_log_loss"
            | "neg_max_error"
            | "neg_mean_absolute_error"
            | "neg_mean_absolute_percentage_error"
            | "neg_mean_gamma_deviance"
            | "neg_mean_poisson_deviance"
            | "neg_mean_squared_error"
            | "neg_mean_squared_log_error"
            | "neg_median_absolute_error"
            | "neg_negative_likelihood_ratio"
            | "neg_root_mean_squared_error"
            | "neg_root_mean_squared_log_error"
            | "normalized_mutual_info_score"
            | "positive_likelihood_ratio"
            | "precision"
            | "precision_macro"
            | "precision_micro"
            | "precision_samples"
            | "precision_weighted"
            | "r2"
            | "rand_score"
            | "recall"
            | "recall_macro"
            | "recall_micro"
            | "recall_samples"
            | "recall_weighted"
            | "roc_auc"
            | "roc_auc_ovo"
            | "roc_auc_ovo_weighted"
            | "roc_auc_ovr"
            | "roc_auc_ovr_weighted"
            | "top_k_accuracy"
            | "v_measure_score"
    )
}
