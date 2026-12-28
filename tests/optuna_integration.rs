use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("optuna_integration/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("integrations.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn deprecated_integration_classes_rewrites_pycma_and_flags_callbacks() {
    let source = r"import optuna_integration
from optuna_integration import (
    CometCallback,
    MLflowCallback,
    PyCmaSampler,
    TensorBoardCallback,
    TensorFlowPruningHook,
    TrackioCallback,
    XGBoostPruningCallback,
)

def build(trial):
    a = PyCmaSampler(seed=0)
    b = MLflowCallback()
    c = optuna_integration.WeightsAndBiasesCallback()
    d = TensorBoardCallback('logs', metric_name='rmse')
    e = CometCallback()
    f = TrackioCallback()
    g = TensorFlowPruningHook(trial, None, 'loss', 10)
    ok = XGBoostPruningCallback(trial, 'validation-rmse')
    return a, b, c, d, e, f, g, ok
";
    let diags = check("deprecated-integration-classes", source);
    assert_eq!(diags.len(), 7);
    assert!(diags[0].fix.is_some());
    assert!(diags[1..].iter().all(|d| d.fix.is_none()));

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("import optuna\n"));
    assert!(fixed.contains("a = optuna.samplers.CmaEsSampler(seed=0)"));
    assert_eq!(check("deprecated-integration-classes", &fixed).len(), 6);
}

#[test]
fn lightgbm_tuner_missing_valid_sets_checks_kwarg_positional_and_splats() {
    let source = r"from optuna_integration import LightGBMTuner

def tune(params, dtrain, dval, args, kwargs):
    a = LightGBMTuner(params, dtrain)
    b = LightGBMTuner(params, dtrain, valid_sets=None)
    ok1 = LightGBMTuner(params, dtrain, valid_sets=[dval])
    ok2 = LightGBMTuner(params, dtrain, 100, [dval])
    ok3 = LightGBMTuner(params, dtrain, **kwargs)
    ok4 = LightGBMTuner(params, *args)
    return a, b, ok1, ok2, ok3, ok4
";
    let diags = check("lightgbm-tuner-missing-valid-sets", source);
    assert_eq!(diags.len(), 2);
}

#[test]
fn lightgbm_tuner_deprecated_feature_args_deletes_both_kwargs() {
    let source = r#"from optuna_integration import LightGBMTuner, LightGBMTunerCV

def tune(params, dtrain, dval):
    a = LightGBMTuner(params, dtrain, valid_sets=[dval], feature_name=["a"], categorical_feature=["b"])
    b = LightGBMTunerCV(params, dtrain, categorical_feature=["cat"])
    ok = LightGBMTuner(params, dtrain, valid_sets=[dval], feature_name=None, categorical_feature=None)
    return a, b, ok
"#;
    let diags = check("lightgbm-tuner-deprecated-feature-args", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("a = LightGBMTuner(params, dtrain, valid_sets=[dval])"));
    assert!(fixed.contains("b = LightGBMTunerCV(params, dtrain)"));
    assert!(check("lightgbm-tuner-deprecated-feature-args", &fixed).is_empty());
}

#[test]
fn lightgbm_tuner_cv_regression_stratified_sets_stratified_false() {
    let source = r#"from optuna_integration import LightGBMTunerCV

def tune(dtrain, folds, kwargs):
    a = LightGBMTunerCV({"objective": "regression", "metric": "rmse"}, dtrain, nfold=5)
    b = LightGBMTunerCV(params={"objective": "huber"}, train_set=dtrain, stratified=True)
    ok1 = LightGBMTunerCV({"objective": "regression"}, dtrain, stratified=False)
    ok2 = LightGBMTunerCV({"objective": "rmse"}, dtrain, folds=folds)
    ok3 = LightGBMTunerCV({"objective": "binary"}, dtrain, nfold=5)
    ok4 = LightGBMTunerCV({"objective": "l2"}, dtrain, **kwargs)
    return a, b, ok1, ok2, ok3, ok4
"#;
    let diags = check("lightgbm-tuner-cv-regression-stratified", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(
        r#"a = LightGBMTunerCV({"objective": "regression", "metric": "rmse"}, dtrain, nfold=5, stratified=False)"#
    ));
    assert!(fixed.contains(
        r#"b = LightGBMTunerCV(params={"objective": "huber"}, train_set=dtrain, stratified=False)"#
    ));
    assert!(check("lightgbm-tuner-cv-regression-stratified", &fixed).is_empty());
}

#[test]
fn optuna_search_cv_nonpositive_max_iter_rewrites_zero_and_negative() {
    let source = r"from optuna_integration import OptunaSearchCV

def run(est, dists):
    a = OptunaSearchCV(est, dists, max_iter=0)
    b = OptunaSearchCV(est, dists, max_iter=-5)
    ok = OptunaSearchCV(est, dists, max_iter=200)
    return a, b, ok
";
    let diags = check("optuna-search-cv-nonpositive-max-iter", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("a = OptunaSearchCV(est, dists, max_iter=100)"));
    assert!(fixed.contains("b = OptunaSearchCV(est, dists, max_iter=100)"));
    assert!(check("optuna-search-cv-nonpositive-max-iter", &fixed).is_empty());
}
