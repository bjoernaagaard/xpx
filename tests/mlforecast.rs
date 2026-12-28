use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn check(source: &str) -> xpx::FileCheckResult {
    let rules = RuleSet::from_selectors(&["mlforecast".to_string()], &[]).expect("valid pack");
    xpx::check_source(source, Path::new("sample.py"), &rules)
}

#[test]
fn global_target_without_inverse_flags_and_fixes_known_bijections() {
    let source = "\
import numpy as np
from mlforecast.target_transforms import GlobalSklearnTransformer
from sklearn.preprocessing import FunctionTransformer, StandardScaler

a = GlobalSklearnTransformer(FunctionTransformer(np.log1p))
b = GlobalSklearnTransformer(transformer=FunctionTransformer(func=np.log, inverse_func=None))
c = GlobalSklearnTransformer(FunctionTransformer(np.cbrt))
ok1 = GlobalSklearnTransformer(FunctionTransformer(np.log1p, inverse_func=np.expm1))
ok2 = GlobalSklearnTransformer(StandardScaler())

def shadowed(GlobalSklearnTransformer):
    return GlobalSklearnTransformer(FunctionTransformer(np.log1p))
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![5, 6, 7]);
    assert!(res.diagnostics[0].fix.is_some());
    assert!(res.diagnostics[1].fix.is_some());
    assert!(res.diagnostics[2].fix.is_none());

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("FunctionTransformer(np.log1p, inverse_func=np.expm1)"));
    assert!(fixed.contains("FunctionTransformer(func=np.log, inverse_func=np.exp)"));
    let remaining: Vec<usize> = check(&fixed)
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(remaining, vec![7]);
}

#[test]
fn target_robust_invalid_scale_autofixes_and_ignores_coreforecast_scaler() {
    let source = "\
from coreforecast.scalers import LocalRobustScaler as CfScaler
from mlforecast.target_transforms import LocalRobustScaler

bad = LocalRobustScaler(scale=\"std\")
ok1 = LocalRobustScaler(scale=\"iqr\")
ok2 = LocalRobustScaler(\"mad\")
other = CfScaler(scale=\"std\")
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("LocalRobustScaler(scale=\"iqr\")"));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn weight_col_on_pipeline_detects_unrouted_and_skips_routed_or_non_pipeline() {
    let unrouted = "\
from mlforecast import MLForecast
from sklearn.linear_model import Ridge
from sklearn.pipeline import Pipeline, make_pipeline
from sklearn.preprocessing import StandardScaler

def run(train):
    pipe = Pipeline([(\"s\", StandardScaler()), (\"r\", Ridge())])
    mlf1 = MLForecast(models={\"p\": pipe}, freq=\"D\", lags=[1])
    mlf1.fit(train, weight_col=\"w\")
    mlf2 = MLForecast(models=[make_pipeline(StandardScaler(), Ridge())], freq=\"D\", lags=[1])
    mlf2.cross_validation(train, n_windows=2, h=7, weight_col=\"w\")
    mlf2.fit(train, weight_col=None)
    mlf_ok = MLForecast(models=[Ridge()], freq=\"D\", lags=[1])
    mlf_ok.fit(train, weight_col=\"w\")
";
    let res = check(unrouted);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![9, 11]);

    let routed = "\
import sklearn
from mlforecast import MLForecast
from sklearn.linear_model import Ridge
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler

def run(train):
    with sklearn.config_context(enable_metadata_routing=True):
        mlf = MLForecast(models=[make_pipeline(StandardScaler(), Ridge())], freq=\"D\", lags=[1])
        mlf.fit(train, weight_col=\"w\")
";
    assert!(check(routed).diagnostics.is_empty());
}
