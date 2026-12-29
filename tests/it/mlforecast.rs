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
from math import log1p
from mlforecast.target_transforms import GlobalSklearnTransformer
from sklearn.preprocessing import FunctionTransformer, StandardScaler

a = GlobalSklearnTransformer(FunctionTransformer(np.log1p))
b = GlobalSklearnTransformer(transformer=FunctionTransformer(func=np.log, inverse_func=None))
c = GlobalSklearnTransformer(FunctionTransformer(log1p))
d = GlobalSklearnTransformer(FunctionTransformer(np.cbrt))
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
    assert_eq!(lines, vec![6, 7, 8, 9]);
    assert!(res.diagnostics[0].fix.is_some());
    assert!(res.diagnostics[1].fix.is_some());
    assert!(res.diagnostics[2].fix.is_some());
    assert!(res.diagnostics[3].fix.is_none());

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("import math\n"));
    assert!(!fixed.contains("import math as math"));
    assert!(fixed.contains(
        "a = GlobalSklearnTransformer(FunctionTransformer(np.log1p, inverse_func=np.expm1))"
    ));
    assert!(fixed.contains("b = GlobalSklearnTransformer(transformer=FunctionTransformer(func=np.log, inverse_func=np.exp))"));
    assert!(fixed.contains(
        "c = GlobalSklearnTransformer(FunctionTransformer(log1p, inverse_func=math.expm1))"
    ));
    let remaining: Vec<usize> = check(&fixed)
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    // Adding `import math` shifts line 9 to line 10.
    assert_eq!(remaining, vec![10]);
}

#[test]
fn global_target_without_inverse_keeps_numpy_and_math_inverses_distinct() {
    let source = "\
from numpy import log1p as nlog
from math import log1p as mlog
from mlforecast.target_transforms import GlobalSklearnTransformer
from sklearn.preprocessing import FunctionTransformer

a = GlobalSklearnTransformer(FunctionTransformer(nlog))
b = GlobalSklearnTransformer(FunctionTransformer(mlog))
";
    let res1 = check(source);
    assert_eq!(res1.diagnostics.len(), 2);
    let (after1, count1) = apply_fixes(source, &res1.diagnostics, true);
    let res2 = check(&after1);
    let (fixed, count2) = apply_fixes(&after1, &res2.diagnostics, true);
    assert_eq!(count1 + count2, 2);
    assert!(fixed.contains("import numpy as np\n"));
    assert!(fixed.contains("import math\n"));
    assert!(!fixed.contains("import math as math"));
    assert!(fixed.contains(
        "a = GlobalSklearnTransformer(FunctionTransformer(nlog, inverse_func=np.expm1))"
    ));
    assert!(fixed.contains(
        "b = GlobalSklearnTransformer(FunctionTransformer(mlog, inverse_func=math.expm1))"
    ));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn global_target_without_inverse_defers_fix_during_concurrent_numpy_alias_rename() {
    let source = "\
import numpy as other
from mlforecast.target_transforms import GlobalSklearnTransformer
from sklearn.preprocessing import FunctionTransformer

tfm = GlobalSklearnTransformer(FunctionTransformer(other.log1p))
";
    let rules = RuleSet::from_selectors(
        &[
            "mlforecast/global-target-without-inverse".to_string(),
            "numpy/numpy-import-alias".to_string(),
        ],
        &[],
    )
    .expect("valid rules");

    // Pass 1 renames `other` -> `np` without emitting a stale `other.expm1`.
    let pass1 = xpx::check_source(source, Path::new("sample.py"), &rules);
    let (after1, _) = apply_fixes(source, &pass1.diagnostics, true);
    assert!(!after1.contains("other.expm1"));
    assert!(after1.contains("import numpy as np"));

    // Pass 2 adds `inverse_func=np.expm1` cleanly.
    let pass2 = xpx::check_source(&after1, Path::new("sample.py"), &rules);
    let (after2, _) = apply_fixes(&after1, &pass2.diagnostics, true);
    assert!(after2.contains("FunctionTransformer(np.log1p, inverse_func=np.expm1)"));
    assert!(
        xpx::check_source(&after2, Path::new("sample.py"), &rules)
            .diagnostics
            .is_empty()
    );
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
    assert!(fixed.contains("bad = LocalRobustScaler(scale=\"iqr\")"));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn weight_col_on_pipeline_checks_models_only_and_skips_routed_or_wrapped() {
    let unrouted = "\
from mlforecast import MLForecast
from mlforecast.target_transforms import GlobalSklearnTransformer
from sklearn.linear_model import Ridge
from sklearn.pipeline import Pipeline, make_pipeline
from sklearn.preprocessing import StandardScaler

def run(train, wrap):
    pipe = Pipeline([(\"s\", StandardScaler()), (\"r\", Ridge())])
    mlf1 = MLForecast(models={\"p\": pipe}, freq=\"D\", lags=[1])
    mlf1.fit(train, weight_col=\"w\")
    mlf2 = MLForecast(models=[make_pipeline(StandardScaler(), Ridge())], freq=\"D\", lags=[1])
    mlf2.cross_validation(train, n_windows=2, h=7, weight_col=\"w\")
    mlf2.fit(train, weight_col=None)
    mlf_ok = MLForecast(models=[Ridge()], freq=\"D\", lags=[1])
    mlf_ok.fit(train, weight_col=\"w\")
    mlf_tfm = MLForecast(
        models=[Ridge()],
        freq=\"D\",
        target_transforms=[GlobalSklearnTransformer(make_pipeline(StandardScaler(), StandardScaler()))],
    )
    mlf_tfm.fit(train, weight_col=\"w\")
    mlf_wrapped = MLForecast(models=[wrap(make_pipeline(StandardScaler(), Ridge()))], freq=\"D\")
    mlf_wrapped.fit(train, weight_col=\"w\")
";
    let res = check(unrouted);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![10, 12]);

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

#[test]
fn intervals_require_adjacent_uncalibrated_fit_and_resolved_receiver() {
    let src = "from mlforecast import MLForecast as Model
m = Model()
m.fit(df, prediction_intervals=None)
m.predict(4, level=(90.5,))
m.fit(df)
m.predict(h=horizon, level=[95])
m.fit(df, **kwargs)
m.predict(2, level=[95])
m.fit(df)
m.predict(2, level=levels)
if flag:
    m.fit(df)
m.predict(2, level=[95])
def rebound():
    m = Model()
    m = other
    m.fit(df)
    return m.predict(1, level=[95])
def shadow(Model):
    m = Model()
    m.fit(df)
    return m.predict(1, level=[95])
";
    let result = check(src);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(src, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("from mlforecast.utils import PredictionIntervals"));
    assert!(
        fixed.contains("m.fit(df, prediction_intervals=PredictionIntervals(n_windows=2, h=4))")
    );
    let after = check(&fixed);
    assert!(after.syntax_error.is_none());
    assert_eq!(after.diagnostics.len(), 1);
}
