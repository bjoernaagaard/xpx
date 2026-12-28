use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn xgboost_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid xgboost rule selector")
}

#[test]
fn xgboost_early_stop_on_test_covers_callback_and_metrics() {
    let source = "\
from sklearn.metrics import roc_auc_score
from sklearn.model_selection import train_test_split
from xgboost import XGBClassifier
from xgboost.callback import EarlyStopping

def bad_callback(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y)
    stop = EarlyStopping(rounds=5)
    model = XGBClassifier(callbacks=[stop])
    model.fit(X_train, y_train, eval_set=[(X_test, y_test)])
    return roc_auc_score(y_test, model.predict_proba(X_test))

def good_separate_val(X, y):
    X_dev, X_test, y_dev, y_test = train_test_split(X, y)
    X_train, X_val, y_train, y_val = train_test_split(X_dev, y_dev)
    model = XGBClassifier(early_stopping_rounds=5)
    model.fit(X_train, y_train, eval_set=[(X_val, y_val)])
    return model.score(X_test, y_test)
";
    let rule_set = xgboost_rules("xgboost/early-stop-on-test");
    let res = xpx::check_source(source, Path::new("xgb_es.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![10]);
}

#[test]
fn shuffled_cv_uses_module_wide_splitter_evidence_and_resolved_calls() {
    let source = "from xgboost import cv as validate
import xgboost as xgb
validate(params, data)
def f(data):
    xgb.cv(params, data, shuffle=True)
    validate(params, data, folds=folds)
    validate(params, data, shuffle=False)
    validate(params, data, **options)
def shadow(validate):
    validate(params, data)
other.cv(params, data)
";
    let rules = xgboost_rules("xgboost/cv-shuffled-time-series");
    let path = Path::new("cv.py");
    assert!(
        xpx::check_source(source, path, &rules)
            .diagnostics
            .is_empty()
    );
    let source =
        format!("{source}from sklearn.model_selection import TimeSeriesSplit as Forward\n");
    let result = xpx::check_source(&source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(&source, &result.diagnostics, true);
    assert_eq!(count, 2);
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn callback_reuse_requires_the_same_unshadowed_binding_in_the_loop_body() {
    let source = "from xgboost.callback import EarlyStopping as Stop
from xgboost import train as fit
stop = Stop(rounds=5)
for p in params:
    fit(p, data, callbacks=(stop,))
    other.train(p, data, callbacks=[stop])
else:
    fit(p, data, callbacks=[stop])
def f(Stop):
    cb = Stop(2)
    for p in params:
        fit(p, data, callbacks=[cb])
def rebound():
    cb = Stop(3)
    for p in params:
        cb = factory()
        fit(p, data, callbacks=[cb])
";
    let rules = xgboost_rules("xgboost/reused-early-stopping-callback");
    let path = Path::new("loop.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("callbacks=(Stop(rounds=5),)"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn quantile_references_need_distinct_constructors_and_no_unpacking() {
    let source = r#"from xgboost import DMatrix, QuantileDMatrix as Q, train
import pytest
data = DMatrix(X)
alias = data
other = DMatrix(X)
train({}, data, evals=[(Q(X, ref=alias), "same")])
train({}, data, evals=[(Q(X, ref=other), "wrong")])
train({}, data, evals=[(Q(X, **kwargs), "unknown")])
train({}, data, evals=[(other_lib.QuantileDMatrix(X), "other")])
valid = Q(X)
train({}, data, evals=[(valid, "valid")])
with pytest.raises(ValueError):
    train({}, data, evals=[(Q(X), "invalid")])
"#;
    let rules = xgboost_rules("xgboost/quantile-eval-without-train-ref");
    let path = Path::new("matrix.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert_eq!(fixed.matches("ref=data").count(), 2);
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn gpu_hist_respects_overrides_and_legacy_branches() {
    let source = r#"from xgboost import XGBModel as Model
import xgboost as x
Model(tree_method=("gpu_" "hist"))
Model(booster="gblinear", tree_method="gpu_hist")
x.cv({"tree_method":"gpu_hist", **params}, data)
x.cv({**params, "tree_method":"gpu_hist"}, data)
if x.__version__ < "3.1":
    x.train({"tree_method":"gpu_hist"}, data)
else:
    x.train({"tree_method":"gpu_hist"}, data)
def f(x):
    x.train({"tree_method":"gpu_hist"}, data)
if cond:
    pass
elif x.__version__ < "3.1":
    def build(x):
        return Model(tree_method="gpu_hist")
import pytest
with pytest.raises(x.core.XGBoostError):
    class Demo:
        model = Model(tree_method="gpu_hist")
    def make(model=Model(tree_method="gpu_hist")):
        return model
"#;
    let rules = xgboost_rules("xgboost/removed-gpu-hist");
    let path = Path::new("gpu.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [3, 6, 10]
    );
    assert_eq!(apply_fixes(source, &result.diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"Model(tree_method="hist", device="cuda")"#));
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn quantile_fixes_require_an_unconditionally_available_local() {
    let source = "from xgboost import QuantileDMatrix as Q, train
from models import training as data
train({}, data, evals=[(Q(X), 'v')])
valid = Q(X)
scores = [train({}, batch, evals=[(valid, 'v')]) for batch in batches]
other = Q(X)
run = lambda batch: train({}, batch, evals=[(other, 'v')])
def run_if_enabled(X, enabled):
    if enabled:
        training = Q(X)
    valid = Q(X)
    return train({}, training, evals=[(valid, 'v')]) if enabled else valid
";
    let rules = xgboost_rules("xgboost/quantile-eval-without-train-ref");
    let result = xpx::check_source(source, Path::new("matrix.py"), &rules);
    assert_eq!(result.diagnostics.len(), 4);
    assert_eq!(apply_fixes(source, &result.diagnostics, true).1, 0);
}

#[test]
fn callback_copy_is_isolated_from_import_renames() {
    let source = "from xgboost.callback import EarlyStopping as Stop
import xgboost as xgb
cb = Stop(2)
for p in grid:
    xgb.train(p, data, callbacks=[cb])
";
    let rules = RuleSet::from_selectors(
        &[
            "xgboost/reused-early-stopping-callback".into(),
            "python/import-alias".into(),
        ],
        &[],
    )
    .expect("valid selectors");
    let result = xpx::check_source(source, Path::new("loop.py"), &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("cb = EarlyStopping(2)") && fixed.contains("callbacks=[cb]"));
}

#[test]
fn quantile_batch_limit_requires_a_declared_floor_for_safe_removal() {
    use ruff_diagnostics::Applicability;
    use xpx::config::Config;

    let source = "import xgboost as x
from xgboost import ExtMemQuantileDMatrix as Matrix
Matrix(X, max_quantile_batches=4, label=y)
x.QuantileDMatrix(X, max_quantile_batches=limit())
Matrix(X, max_quantile_batches=2, **options)
Matrix(max_quantile_batches=2, data=X)
Matrix(X, # note
       max_quantile_batches=2)
Matrix(X, max_quantile_batches=(None))
if Version(x.__version__) < Version('3.3.0'):
    Matrix(X, max_quantile_batches=2)
else:
    Matrix(X, max_quantile_batches=2)
def shadow(Matrix):
    Matrix(X, max_quantile_batches=2)
from other import Batch
class Conditional:
    if flag:
        from xgboost import QuantileDMatrix as Batch
    Batch(X, max_quantile_batches=2)
";
    let rules = xgboost_rules("xgboost/ineffective-max-quantile-batches");
    let path = Path::new("batch.py");
    for (spec, safety) in [
        ("", Applicability::Unsafe),
        (">=3.2", Applicability::Unsafe),
        (">=3.3", Applicability::Safe),
    ] {
        let config = if spec.is_empty() {
            Config::default()
        } else {
            Config::parse_pyproject_toml(
                &format!("[tool.xpx.library-versions]\nxgboost = '{spec}'"),
                Path::new("."),
                None,
            )
            .unwrap()
            .unwrap()
        };
        let res = xpx::check_source_with_config(source, path, &rules, &config);
        assert_eq!(
            res.diagnostics
                .iter()
                .map(|d| d.location.line.get())
                .collect::<Vec<_>>(),
            [3, 4, 5, 6, 8, 13]
        );
        assert_eq!(
            res.diagnostics
                .iter()
                .filter_map(|d| d.fix.as_ref().map(ruff_diagnostics::Fix::applicability))
                .collect::<Vec<_>>(),
            [safety; 2]
        );
        let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
        assert_eq!(count, 2);
        assert!(fixed.contains("Matrix(X, label=y)"));
        assert!(
            xpx::check_source(&fixed, path, &rules)
                .syntax_error
                .is_none()
        );
    }
}
