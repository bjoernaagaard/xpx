//! Hermetic differential regression fixtures distilled from a one-time `xpd 12.4.0`
//! comparison against pinned public scientific Python repositories (GitHub issue #31).
//!
//! Every fixture below is a minimal, MIT-clean synthetic reproduction — no third-party
//! repository code is copied and no runtime `xpd` dependency is required.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use xpx::CheckOptions;
use xpx::config::Config;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn check_rule(rule_id: &str, source: &str) -> xpx::FileCheckResult {
    let rules = RuleSet::from_selectors(&[rule_id.to_owned()], &[]).expect("valid rule selector");
    let res = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(
        res.syntax_error.is_none(),
        "unexpected syntax error for {rule_id}: {:?}",
        res.syntax_error
    );
    res
}

fn diag_lines(rule_id: &str, source: &str) -> Vec<usize> {
    check_rule(rule_id, source)
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect()
}

fn diag_positions(rule_id: &str, source: &str) -> Vec<(usize, usize)> {
    check_rule(rule_id, source)
        .diagnostics
        .iter()
        .map(|d| (d.location.line.get(), d.location.column.get()))
        .collect()
}

fn assert_lines(rule_id: &str, source: &str, expected: &[usize]) {
    assert_eq!(diag_lines(rule_id, source), expected);
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("xpx-diff-oracle-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

// ---------------------------------------------------------------------------
// 1. Genuine xpx bugs discovered by the xpd 12.4.0 oracle and fixed
// ---------------------------------------------------------------------------

#[test]
fn mapie_aci_tracks_self_fit_reassignment_and_preserves_scope_isolation() {
    let rule = "mapie/aci-without-infinite-bounds";

    // Real-world idiom: `model = TimeSeriesRegressor(..., method="aci")` followed by
    // `model = model.fit(...)` inside a rolling loop must still flag `model.predict(...)`.
    let rolling_fit = r#"from mapie.regression import TimeSeriesRegressor

model = TimeSeriesRegressor(estimator, method="aci")
for step in range(n_steps):
    model = model.fit(x_train, y_train)
    pred, intervals = model.predict(x_test, confidence_level=0.9)
    model.adapt_conformal_inference(x_test, y_test, gamma=0.05)
"#;
    let res = check_rule(rule, rolling_fit);
    assert_eq!(
        res.diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        vec![6]
    );
    let (fixed, applied) = apply_fixes(rolling_fit, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert!(fixed.contains("allow_infinite_bounds=True"), "{fixed}");
    assert_lines(rule, &fixed, &[]);

    // Negative: `set_params` could change `method`, so reassignment via `set_params` stays silent.
    let set_params_src = r#"from mapie.regression import TimeSeriesRegressor

model = TimeSeriesRegressor(estimator, method="aci")
model = model.set_params(method="enbpi")
model.predict(x_test)
model.adapt_conformal_inference(x_test, y_test, gamma=0.05)
"#;
    assert_lines(rule, set_params_src, &[]);

    // Intentional divergence vs xpd 12.4.0: unrelated functions sharing the local name `reg`
    // must not leak `method="aci"` / `adapt_conformal_inference` across lexical scopes.
    let cross_scope = r#"from mapie.regression import TimeSeriesRegressor

def test_enbpi(X, y):
    reg = TimeSeriesRegressor(cv=-1)
    reg.fit(X, y)
    return reg.predict(X, confidence_level=0.9)

def test_aci(X, y):
    reg = TimeSeriesRegressor(method="aci")
    reg.fit(X, y)
    reg.adapt_conformal_inference(X, y, gamma=0.05)
"#;
    assert_lines(rule, cross_scope, &[]);
}

#[test]
fn numpy_growth_in_loop_reports_branched_concatenate_without_false_positives() {
    let rule = "numpy/growth-in-loop";

    // Genuine xpx bug fixed: two `if`/`else` branches both growing the same array previously
    // suppressed each other via `any_over_body`.
    let branched = r"import numpy as np

def collect_series(items):
    out = np.array([])
    for i, item in enumerate(items):
        if i != 1:
            out = np.concatenate([out, item])
        else:
            out = np.concatenate([out, np.full(len(item), np.nan)])
    return out
";
    let res = check_rule(rule, branched);
    assert_eq!(
        res.diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        vec![7, 9]
    );
    assert!(
        res.diagnostics.iter().all(|d| d.fix.is_none()),
        "branched growth must not emit a single-assignment loop-collapse fix"
    );

    // Negatives: reading `out` in a condition, resetting `out`, or preceding `np.delete` must stay silent.
    let negatives = r"import numpy as np

def non_growth_cases(items):
    seen = np.array([0.0])
    for x in items:
        if len(seen) > 3:
            seen = np.concatenate([seen, x])
    trimmed = np.array([1.0, 2.0])
    for x in items:
        trimmed = np.delete(trimmed, 0)
        trimmed = np.append(trimmed, x)
    reset = np.array([])
    for i, x in enumerate(items):
        if i == 0:
            reset = np.zeros(2)
        else:
            reset = np.concatenate([reset, x])
    return seen, trimmed, reset
";
    assert_lines(rule, negatives, &[]);
}

// ---------------------------------------------------------------------------
// 2. Documented intentional divergences (xpx semantic/safety/parser improvements)
// ---------------------------------------------------------------------------

#[test]
fn arch_expected_to_raise_and_scoped_mamean_tracking() {
    // `arch/arch-ignored-argument`: `max_lags` inside `pytest.raises` is intentionally suppressed.
    let ignored_arg = r"import pytest
from arch.unitroot import ADF

def test_bad_max_lags_type(series):
    with pytest.raises(TypeError):
        ADF(series, lags=2, max_lags=2.5)
    ADF(series, lags=2, max_lags=10)
";
    assert_lines("arch/arch-ignored-argument", ignored_arg, &[7]);

    // `arch/reindex-is-default`: tracks `MAMean` and function-scoped `ConstantMean` even when
    // another function in the same module reuses the local variable name `model`.
    let reindex_src = r#"from arch.univariate import ConstantMean, GARCH, MAMean

def unrelated():
    model = object()
    return model

def test_ma_and_constant(y):
    model = MAMean(y, lags=2, volatility=GARCH())
    res = model.fit(disp="off")
    a = res.forecast(horizon=3, reindex=False)
    cm = ConstantMean(y, volatility=GARCH())
    fixed = cm.fix(res.params)
    b = fixed.forecast(horizon=3, reindex=False)
    return a, b
"#;
    assert_lines("arch/reindex-is-default", reindex_src, &[10, 13]);
}

#[test]
fn mapie_calibrate_on_training_rows_tracks_prefit_scope_and_same_rows_fit() {
    let rule = "mapie/calibrate-on-training-rows";
    let source = r#"from mapie.calibration import VennAbersCalibrator
from mapie.conditional_conformal_prediction import ConditionalSplitConformalRegressor
from sklearn.linear_model import LinearRegression

def other_cv(X_train, y_train):
    va = VennAbersCalibrator(cv=3)
    va.fit(X_train, y_train)

def prefit_on_train(X_train, y_train):
    va = VennAbersCalibrator(cv="prefit")
    va.fit(X_train, y_train)

def fitted_then_conformalized(X_conf, y_conf, phi):
    est = LinearRegression().fit(X_conf, y_conf)
    reg = ConditionalSplitConformalRegressor(feature_map=phi, estimator=est, prefit=True)
    return reg.conformalize(X_conf, y_conf)
"#;
    assert_lines(rule, source, &[11, 16]);
}

#[test]
fn numpy_complex_scaling_and_identity_comparisons_stay_safe() {
    // `1j * np.ones(2)` must NOT be rewritten to `np.full(2, 1j, dtype=np.float64)` (drops imag).
    let complex_scale = r"import numpy as np
a = 1j * np.ones(2)
b = 3.0 * np.ones(2)
";
    assert_lines("numpy/array-construction", complex_scale, &[3]);

    // `is not None` cannot be vectorized elementwise on a NumPy ndarray.
    let identity_comp = r"import numpy as np
failed = np.array([err is not None for err in errors])
scaled = np.array([x * 2.0 for x in values])
";
    assert_lines("numpy/per-value-comprehension", identity_comp, &[3]);
}

#[test]
fn pandas_excludes_range_loops_and_plain_dicts_on_column_loop_and_round_trip() {
    let col_loop = r"import numpy as np
import pandas as pd

def numeric_and_dict_loops(arr, keys, df, cols):
    out = []
    for i in range(arr.shape[1]):
        out.append(arr[:, i].mean())
    lookup = {}
    for k in keys:
        lookup[k] = arr.mean()
    means = [lookup[k].mean() for k in keys]
    df_means = [df[c].mean() for c in cols]
    return out, means, df_means
";
    assert_lines("pandas/column-loop", col_loop, &[12]);

    let round_trip = r#"import pandas as pd

def dict_write_only(s1, s2, s3):
    opts = {}
    opts["hold_back"] = 30
    return s1.to_numpy(), s2.to_numpy(), s3.to_numpy(), opts

def frame_round_trip(df):
    a = df["a"].to_numpy()
    b = df["b"].to_numpy()
    c = df["c"].to_numpy()
    df["d"] = a + b + c
    return df
"#;
    assert_lines("pandas/numpy-round-trip", round_trip, &[8]);
}

#[test]
fn python_unparenthesized_generator_spans_and_single_line_call_wrapping() {
    // A single-line generator wrapped inside multi-line call parens is NOT a multi-line comprehension.
    let wrapped_single_line = r"def total(xs):
    return sum(
        x * x for x in xs
    )
";
    assert_lines("python/comprehension-multi-line", wrapped_single_line, &[]);

    // Multi-line unparenthesized generator spans start on the generator element expression (line 3),
    // not the enclosing call's `(` (line 2).
    let multiline_gen = r#"def collect(rows, groups, defaults):
    rows.extend(
        {"k": item, **defaults}
        for group in groups
        for item in group
    )
"#;
    assert_eq!(
        diag_positions("python/comprehension-multi-line", multiline_gen),
        vec![(3, 9)]
    );
    assert_eq!(
        diag_positions("python/comprehension-two-fors", multiline_gen),
        vec![(3, 9)]
    );
    assert_eq!(
        diag_positions("python/comprehension-merges-dicts", multiline_gen),
        vec![(3, 9)]
    );

    // Single-line two-for generator inside `all(...)`: starts at first expr token, not `(`.
    let single_line_two_for = "ok = all(item.valid for group in groups for item in group)\n";
    assert_eq!(
        diag_positions("python/comprehension-two-fors", single_line_two_for),
        vec![(1, 10)]
    );
}

#[test]
fn python_semantic_and_structural_divergences() {
    // `python/dict-str-any`: catches PEP 604 unions and nested `Callable` annotations.
    let typing_src = r#"from collections.abc import Callable, Mapping
from typing import Any

def build(
    cb: Callable[[dict[str, Any]], int],
) -> str | Mapping[str, Any]:
    return ""
"#;
    assert_lines("python/dict-str-any", typing_src, &[5, 6]);

    // `python/error-message-prefix`: intervening conditional reassignment stays silent,
    // while an uninterrupted local f-string raises a diagnostic.
    let err_prefix = r#"def with_branch(name, extra=None):
    msg = f"{name!r} failed"
    if extra:
        msg = f"{msg}: {extra}"
    raise ValueError(msg)

def direct(name):
    msg = f"{name!r} failed"
    raise ValueError(msg)
"#;
    assert_lines("python/error-message-prefix", err_prefix, &[8]);

    // `python/import-side-effect`: parenthesized module-level call is still a side effect.
    let side_effect = r"def helper(x):
    return x

(data
 .pipe(helper)
 .head()
)
";
    assert_lines("python/import-side-effect", side_effect, &[4]);

    // `python/repeated-block`: non-contiguous interleaved blocks stay silent; contiguous 3x2 fires.
    let repeated = r#"def interleaved(obj):
    a_val = obj.run("a")
    assert a_val.ok
    obj.reset(1)
    b_val = obj.run("b")
    assert b_val.ok
    obj.reset(2)
    c_val = obj.run("c")
    assert c_val.ok

def contiguous(base):
    north_net = base["north_in"] - base["north_out"]
    north_sum = base["north_in"] + base["north_out"]
    south_net = base["south_in"] - base["south_out"]
    south_sum = base["south_in"] + base["south_out"]
    east_net = base["east_in"] - base["east_out"]
    east_sum = base["east_in"] + base["east_out"]
    return {
        "north_net": north_net,
        "north_sum": north_sum,
        "south_net": south_net,
        "south_sum": south_sum,
        "east_net": east_net,
        "east_sum": east_sum,
    }
"#;
    assert_lines("python/repeated-block", repeated, &[11]);

    // `python/setdefault-without-defaultdict`: mixed non-empty/empty dict across branches stays silent.
    let setdefault = r#"def mixed(groups, nodes):
    if groups is None:
        buckets = {"default": [0]}
    else:
        buckets = {}
        for pos, node in enumerate(nodes):
            buckets.setdefault(groups[node], []).append(pos)
    return buckets

def pure_empty(nodes):
    buckets = {}
    for pos, node in enumerate(nodes):
        buckets.setdefault(node, []).append(pos)
    return buckets
"#;
    assert_lines("python/setdefault-without-defaultdict", setdefault, &[13]);

    // `python/unpacked-comprehension`: call keyword unpacking stays silent; dict literal fires.
    let unpacked = r#"def build(items):
    call_res = dict_consumer(**{k: v for k, v in items})
    lit_res = {"fixed": 1, **{k: v for k, v in items}}
    return call_res, lit_res
"#;
    assert_lines("python/unpacked-comprehension", unpacked, &[3]);
}

#[test]
fn python_module_private_name_respects_default_build_dir_exclude() {
    let tmp = TempDirGuard::new("default-excludes");
    let build_file = tmp.path.join("pkg/_build/version_helper.py");
    fs::create_dir_all(build_file.parent().expect("parent")).expect("mkdir");
    fs::write(&build_file, "_RETRIES = 3\n").expect("write");

    let rules = RuleSet::from_selectors(&["python/module-private-name".to_owned()], &[])
        .expect("valid selector");
    let opts = CheckOptions {
        rule_set: rules.clone(),
        ..CheckOptions::default()
    };

    // Directory traversal skips `_build` via DEFAULT_EXCLUDES.
    let dir_summary = xpx::check_paths(std::slice::from_ref(&tmp.path), &opts).expect("check dir");
    assert_eq!(dir_summary.files_checked, 0);
    assert!(dir_summary.diagnostics.is_empty());

    // Passing the file directly (or clearing `exclude` in config) reports the diagnostic.
    let file_summary =
        xpx::check_paths(std::slice::from_ref(&build_file), &opts).expect("check file");
    assert_eq!(file_summary.files_checked, 1);
    assert_eq!(file_summary.diagnostics.len(), 1);
    assert_eq!(file_summary.diagnostics[0].location.line.get(), 1);

    let unexcluded = Config::parse_xpx_toml("exclude = []\n", &tmp.path, None).expect("config");
    let unexcluded_opts = CheckOptions {
        rule_set: rules,
        config: unexcluded,
        ..CheckOptions::default()
    };
    let all_summary =
        xpx::check_paths(std::slice::from_ref(&tmp.path), &unexcluded_opts).expect("check dir");
    assert_eq!(all_summary.files_checked, 1);
    assert_eq!(all_summary.diagnostics.len(), 1);
}

#[test]
fn scipy_local_import_and_sklearn_semantic_import_resolution() {
    // `scipy/stats-in-column-loop`: resolves function-local `from scipy.stats import spearmanr`.
    let scipy_local = r"def check_corr(a, b, n_cols):
    from scipy.stats import spearmanr

    out = []
    for k in range(n_cols):
        out.append(spearmanr(a[:, k], b[:, k]).statistic)
    return out
";
    assert_lines("scipy/stats-in-column-loop", scipy_local, &[6]);

    // `sklearn/*`: non-sklearn classes/functions sharing sklearn names must stay silent even
    // when another `sklearn` submodule is imported in the same file.
    let dask_and_cuml = r#"from dask_ml.linear_model import LogisticRegression
from dask_ml.model_selection import train_test_split
from cuml.ensemble import RandomForestClassifier
from sklearn.datasets import load_iris

def run():
    X, y = load_iris(return_X_y=True)
    X_tr, X_te, y_tr, y_te = train_test_split(X, y)
    clf = LogisticRegression(penalty="l2")
    rf = RandomForestClassifier(n_estimators=10)
    return clf, rf, X_tr, X_te, y_tr, y_te
"#;
    assert_lines("sklearn/deprecated-in-sklearn", dask_and_cuml, &[]);
    assert_lines("sklearn/missing-random-state", dask_and_cuml, &[]);

    // `sklearn/metadata-routing`: `skfolio.model_selection.cross_val_predict` is not sklearn.
    let skfolio_cv = r#"from sklearn import config_context
from skfolio.model_selection import cross_val_predict

def run(est, X):
    with config_context(enable_metadata_routing=True):
        return cross_val_predict(est, X, params={"w": [1.0]})
"#;
    assert_lines("sklearn/metadata-routing", skfolio_cv, &[]);

    // `sklearn/missing-random-state`: dotted `sklearn.model_selection.train_test_split` fires.
    let dotted_sklearn = r"import sklearn.model_selection

def split(X, y):
    return sklearn.model_selection.train_test_split(X, y, test_size=0.25)
";
    assert_lines("sklearn/missing-random-state", dotted_sklearn, &[4]);
}

// ---------------------------------------------------------------------------
// 3. Cross-pack parity smoke checks (agreed between xpd 12.4.0 and xpx)
// ---------------------------------------------------------------------------

#[test]
fn cross_pack_real_world_parity_fixtures() {
    let optuna_src = r"import optuna
sampler = optuna.samplers.TPESampler()
";
    assert_lines("optuna/unseeded-sampler", optuna_src, &[2]);

    let sklego_src = r#"from sklego.pandas_utils import add_lags
out = add_lags(df, cols=["y"], lags=1)
"#;
    assert_lines("sklego/add-lags-positive", sklego_src, &[2]);

    let skrub_src = r"from skrub import choose_float
lr = choose_float(0.0, 1.0, log=True)
";
    assert_lines("skrub/choose-log-nonpositive-low", skrub_src, &[2]);

    // Polars & Plotly packs were exercised across 27 and 87 real files respectively with 0 diffs.
    let polars_src = r#"import polars as pl
safe_cast = df.select(pl.col("x").cast(pl.Int64, strict=True))
lossy_cast = df.select(pl.col("x").cast(pl.Int64, strict=False))
"#;
    assert_lines("polars/polars-silent-dtype-coercion", polars_src, &[3]);

    let plotly_src = r#"import plotly.graph_objects as go
ok = go.Figure(go.Scatter(x=[1, 2], y=[3, 4]))
dial = go.Figure(go.Indicator(mode="gauge+number", value=42))
"#;
    assert_lines("plotly/gauge-indicator", plotly_src, &[3]);
}
