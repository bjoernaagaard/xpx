use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn lightgbm_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid lightgbm rule selector")
}

#[test]
fn lightgbm_early_stop_on_test_covers_eval_set_and_metrics() {
    let source = "\
import lightgbm as lgb
from sklearn.metrics import accuracy_score
from sklearn.model_selection import train_test_split

def bad_eval_set(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y)
    model = lgb.LGBMClassifier()
    model.fit(X_train, y_train, eval_set=[(X_test, y_test)], callbacks=[lgb.early_stopping(5)])
    preds = model.predict(X_test)
    return accuracy_score(y_test, preds)

def good_refit_before_score(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y)
    model = lgb.LGBMClassifier()
    model.fit(X_train, y_train, eval_X=X_test, eval_y=y_test, callbacks=[lgb.early_stopping(5)])
    model.fit(X_train, y_train)
    return model.score(X_test, y_test)
";
    let rule_set = lightgbm_rules("lightgbm/early-stop-on-test");
    let res = xpx::check_source(source, Path::new("lgb_es.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![8]);
}

#[test]
fn regression_cv_respects_explicit_folds_and_replaces_true_once() {
    let source = r#"from lightgbm import cv as validate
import lightgbm as lgb
validate({"objective":"l2"}, (data),)
validate(params={"objective":"mae"}, stratified=True)
validate({"objective":"mae"}, data, stratified=False)
validate({"objective":"mae"}, data, folds=folds)
validate({"objective":"mae"}, data, 5, folds)
validate({"objective":"mae"}, *args)
validate({"objective":"mae"}, **options)
validate({"objective":"mae", **options}, data)
def f(validate):
    validate({"objective":"mae"}, data)
lgb = other
lgb.cv({"objective":"mae"}, data)
"#;
    let rules = lightgbm_rules("lightgbm/cv-regression-stratified");
    let path = Path::new("cv.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    assert_eq!(apply_fixes(source, &result.diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert_eq!(fixed.matches("stratified=False").count(), 3);
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn round_override_keeps_later_positions_and_ambiguous_aliases_intact() {
    let source = r#"from lightgbm import train as fit
fit({"num_iterations": 3, "n_estimators": 4}, (data), (4), valid_sets=[])
fit({"num_round": 3}, data, num_boost_round=4)
fit({"n_iter": 3}, data, 4, valid)
fit({"n_iter": 3, "max_iter": 2}, data, 4)
fit({"n_iter": 3, **options}, data, 4)
fit({"n_iter": 3}, data, estimate())
fit({"n_iter": 3}, data, 5, num_boost_round=4)
fit({}, data, params={"n_iter": 3}, num_boost_round=4)
"#;
    let rules = lightgbm_rules("lightgbm/boost-round-overridden");
    let path = Path::new("rounds.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 3);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, false);
    assert_eq!(count, 2);
    assert!(fixed.contains("(data), valid_sets=[]"));
    assert!(fixed.contains("data, 4, valid"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none());
    assert_eq!(after.diagnostics.len(), 1);
    assert!(after.diagnostics[0].fix.is_none());
}

#[test]
fn bagging_reuses_zero_aliases_and_excludes_other_sampling_strategies() {
    let source = r#"from lightgbm import train as fit, LGBMModel as Model
Model(subsample=.7, bagging_freq=0)
fit({"sub_row": .7}, data)
Model(subsample=.7, pos_bagging_fraction=.2)
Model(subsample=.7, boosting="dart")
Model(subsample=.7, subsample_freq=freq)
Model(subsample=.7, **kwargs)
fit({"subsample": .7, key: 0}, data)
fit({"bagging": .7, "data_sample_strategy": "goss"}, data)
"#;
    let rules = lightgbm_rules("lightgbm/bagging-without-frequency");
    let path = Path::new("bagging.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("Model(subsample=.7, bagging_freq=1)"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn manual_folds_require_training_indices_and_exclude_pruning() {
    let source = "from lightgbm import train as fit
for i, (tr, te) in enumerate(splitter.split(X)):
    fit(params, X[tr])
for tr, te in splitter.split(X):
    other.train(params, X[tr])
for tr, te in splitter.split(X):
    fit(params, X[te])
for tr, te in splitter.split(X):
    fit(params, X[tr])
    trial.report(loss, 0)
from optuna.integration import LightGBMPruningCallback as Prune
for tr, te in splitter.split(X):
    fit(params, X[tr], callbacks=[Prune(trial, metric)])
for tr, te in splitter.split(X):
    fit(params, [X[tr] for tr in rows])
for tr, te in splitter.split(X):
    if cond:
        def helper():
            return fit(params, X[tr])
def f(fit):
    for tr, te in splitter.split(X):
        fit(params, X[tr])
";
    let rules = lightgbm_rules("lightgbm/lightgbm-manual-cv-loop");
    let result = xpx::check_source(source, Path::new("cv.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].location.line.get(), 2);
}
