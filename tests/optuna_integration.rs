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

#[test]
fn optuna_search_cv_deprecated_distributions_rewrites_all_five_forms() {
    let source = r#"import optuna
from optuna.distributions import (
    DiscreteUniformDistribution,
    IntLogUniformDistribution,
    IntUniformDistribution,
    LogUniformDistribution,
    UniformDistribution,
)
from optuna_integration import OptunaSearchCV

def run(est):
    a = OptunaSearchCV(
        est,
        {
            "u": optuna.distributions.UniformDistribution(0.1, 10.0),
            "lu": optuna.distributions.LogUniformDistribution(1e-3, 10.0),
            "du_pos": optuna.distributions.DiscreteUniformDistribution(0.0, 1.0, (0.1)),
            "du_kw": DiscreteUniformDistribution(low=0.0, high=1.0, q=0.1),
            "iu": IntUniformDistribution(1, 10),
            "ilu": IntLogUniformDistribution(1, 100),
        },
    )
    outside = UniformDistribution(0.1, 10.0)
    return a, outside
"#;
    let diags = check("optuna-search-cv-deprecated-distributions", source);
    assert_eq!(diags.len(), 6);

    let mut fixed = source.to_string();
    let mut total = 0;
    for _ in 0..5 {
        let current = check("optuna-search-cv-deprecated-distributions", &fixed);
        let (next, applied) = apply_fixes(&fixed, &current, true);
        if applied == 0 {
            break;
        }
        fixed = next;
        total += applied;
    }
    assert_eq!(total, 6);
    assert!(fixed.contains("FloatDistribution"));
    assert!(fixed.contains("IntDistribution"));
    assert!(fixed.contains(r#""u": optuna.distributions.FloatDistribution(0.1, 10.0)"#));
    assert!(
        fixed.contains(r#""lu": optuna.distributions.FloatDistribution(1e-3, 10.0, log=True)"#)
    );
    assert!(
        fixed.contains(r#""du_pos": optuna.distributions.FloatDistribution(0.0, 1.0, step=(0.1))"#)
    );
    assert!(fixed.contains(r#""du_kw": FloatDistribution(low=0.0, high=1.0, step=0.1)"#));
    assert!(fixed.contains(r#""iu": IntDistribution(1, 10)"#));
    assert!(fixed.contains(r#""ilu": IntDistribution(1, 100, log=True)"#));
    assert!(check("optuna-search-cv-deprecated-distributions", &fixed).is_empty());
}

#[test]
fn optuna_search_cv_missing_groups_tracks_splitters_set_params_and_chained_fit() {
    let source = r"from optuna import integration
from optuna_integration import OptunaSearchCV
from sklearn.model_selection import GroupKFold, StratifiedGroupKFold

def run(est, dists, X, y, groups):
    splitter = GroupKFold(3)
    a = integration.OptunaSearchCV(est, dists, cv=splitter)
    a.fit(X, y)
    a.fit(X, y, groups=None)
    a.fit(X, y, groups=groups)
    a.fit(X, y, groups)

    b = OptunaSearchCV(est, dists, cv=StratifiedGroupKFold(3))
    b.set_params(cv=3)
    b.fit(X, y)
    b.set_params(cv=StratifiedGroupKFold(3))
    b.fit(X, y)

    OptunaSearchCV(est, dists, cv=GroupKFold(3)).fit(X, y)
";
    let diags = check("optuna-search-cv-missing-groups", source);
    assert_eq!(diags.len(), 4);

    // Shadowing via lambda, comprehension, or loop target must not inherit outer OptunaSearchCV.
    let shadowed = r"from optuna_integration import OptunaSearchCV
from sklearn.model_selection import GroupKFold

def run(est, dists, X, y, others):
    a = OptunaSearchCV(est, dists, cv=GroupKFold(3))
    fn = lambda a: a.fit(X, y)
    comp = [a.fit(X, y) for a in others]
    for a in others:
        a.fit(X, y)
    return fn, comp
";
    assert!(check("optuna-search-cv-missing-groups", shadowed).is_empty());

    // Shadowed import names and unparenthesized named expressions withhold unsafe fixes.
    let fix_guards = r#"from optuna.distributions import DiscreteUniformDistribution
from optuna_integration import OptunaSearchCV, PyCmaSampler

def run(est, optuna, FloatDistribution):
    s = PyCmaSampler(seed=0)
    a = OptunaSearchCV(est, {"du": DiscreteUniformDistribution(0.0, 1.0, q := 0.1)})
    return s, a
"#;
    let dep_cls = check("deprecated-integration-classes", fix_guards);
    assert_eq!(dep_cls.len(), 1);
    assert!(dep_cls[0].fix.is_none());

    let dep_dist = check("optuna-search-cv-deprecated-distributions", fix_guards);
    assert_eq!(dep_dist.len(), 1);
    assert!(dep_dist[0].fix.is_none());
}
