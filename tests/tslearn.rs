use std::path::Path;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn check(id: &str, source: &str, expected: &[usize], fixed: &str) {
    let rules = RuleSet::from_selectors(&[id.to_owned()], &[]).expect("valid rule");
    let path = Path::new("example.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        expected
    );
    let (actual, _) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(actual, fixed);
    let after = xpx::check_source(fixed, path, &rules);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn dbscan_unnormalized_softdtw() {
    let source = r#"from tslearn.clustering import TimeSeriesDBSCAN
import tslearn.clustering as cl
db = TimeSeriesDBSCAN(eps=2.0, min_ts=3, metric="softdtw")
cl.TimeSeriesDBSCAN(metric='softdtw')
other.TimeSeriesDBSCAN(metric='softdtw')
def local(TimeSeriesDBSCAN):
    TimeSeriesDBSCAN(metric='softdtw')
"#;
    let fixed = source
        .replace(
            "min_ts=3, metric=\"softdtw\"",
            "min_ts=3, metric=\"softdtw_normalized\"",
        )
        .replace(
            "cl.TimeSeriesDBSCAN(metric='softdtw'",
            "cl.TimeSeriesDBSCAN(metric=\"softdtw_normalized\"",
        );
    check(
        "tslearn/dbscan-unnormalized-softdtw",
        source,
        &[3, 4],
        &fixed,
    );
}

#[test]
fn dtw_conflicting_constraints() {
    let source = r#"from tslearn.metrics import dtw, compute_mask as mask
dist = dtw(s1, s2, sakoe_chiba_radius=2, itakura_max_slope=2.0)
mask(a,b,global_constraint=0, itakura_max_slope=y, sakoe_chiba_radius=x)
dtw(a,b,global_constraint=1, itakura_max_slope=y, sakoe_chiba_radius=x)
dtw(a,b,sakoe_chiba_radius=None,itakura_max_slope=y)
dist = dtw(s1, s2, global_constraint="sakoe_chiba", sakoe_chiba_radius=2)
"#;
    let fixed = source.replace(", itakura_max_slope=2.0", "").replace(
        "global_constraint=0, itakura_max_slope=y",
        "global_constraint=0",
    );
    check(
        "tslearn/dtw-conflicting-constraints",
        source,
        &[2, 3],
        &fixed,
    );
}

#[test]
fn dtw_mismatched_constraint() {
    let source = r#"from tslearn.metrics import dtw
dist = dtw(s1, s2, global_constraint="itakura", sakoe_chiba_radius=2)
dtw(a,b,global_constraint=2,itakura_max_slope=3)
dtw(a,b,global_constraint=1,sakoe_chiba_radius=3,itakura_max_slope=None)
dtw(a,b,global_constraint=2,sakoe_chiba_radius=1)
"#;
    let fixed = source
        .replace("\"itakura\"", "\"sakoe_chiba\"")
        .replace("constraint=2,itakura", "constraint=\"itakura\",itakura")
        .replace("constraint=1,", "constraint=\"sakoe_chiba\",");
    check(
        "tslearn/dtw-mismatched-constraint",
        source,
        &[2, 3, 4],
        &fixed,
    );
    let rules =
        RuleSet::from_selectors(&["tslearn/dtw-mismatched-constraint".to_owned()], &[]).unwrap();
    let both = "from tslearn.metrics import dtw\ndtw(a,b,global_constraint='sakoe_chiba',sakoe_chiba_radius=2,itakura_max_slope=3)";
    let result = xpx::check_source(both, Path::new("example.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn imputer_constant_missing_value() {
    let source = r#"from tslearn.preprocessing import TimeSeriesImputer
imp = TimeSeriesImputer(method="constant")
TimeSeriesImputer(('constant'),)
TimeSeriesImputer("constant", 0)
TimeSeriesImputer("constant", **options)
TimeSeriesImputer(*args, method='constant')
TimeSeriesImputer(method='constant', value=None)
"#;
    let fixed = source
        .replace("method=\"constant\")", "method=\"constant\", value=0.0)")
        .replace("('constant'),)", "('constant'), value=0.0,)");
    check(
        "tslearn/imputer-constant-missing-value",
        source,
        &[2, 3],
        &fixed,
    );
}

#[test]
fn kmeans_metric_params_mismatch() {
    let source = r#"from tslearn.clustering import TimeSeriesKMeans
km = TimeSeriesKMeans(n_clusters=3, metric="dtw", metric_params={"gamma": 0.5}, random_state=0)
TimeSeriesKMeans(metric_params=params, metric="euclidean")
TimeSeriesKMeans(1,2,3,4, metric_params={})
TimeSeriesKMeans(1,2,3,4,"dtw", metric_params={})
TimeSeriesKMeans(metric_params=None)
TimeSeriesKMeans(metric_params=params, **kw)
TimeSeriesKMeans(metric="dtw", metric_params={"other": {"gamma": 1}})
"#;
    let fixed = source
        .replace(
            "n_clusters=3, metric=\"dtw\"",
            "n_clusters=3, metric=\"softdtw\"",
        )
        .replace("metric_params=params, metric=", "metric=")
        .replace("3,4, metric_params={}", "3,4");
    check(
        "tslearn/kmeans-metric-params-mismatch",
        source,
        &[2, 3, 4],
        &fixed,
    );
}

#[test]
fn kmeans_unseeded_random_state() {
    let source = r#"from tslearn.clustering import TimeSeriesKMeans, KShape as Shape, KernelKMeans
km = TimeSeriesKMeans(n_clusters=3, metric="dtw")
Shape()
KernelKMeans(3,)
KernelKMeans(*args)
Shape(**kwargs)
Shape(random_state=None)
"#;
    let fixed = source
        .replace("metric=\"dtw\")", "metric=\"dtw\", random_state=0)")
        .replace("Shape()", "Shape(random_state=0)")
        .replace("(3,)", "(3, random_state=0,)");
    check(
        "tslearn/kmeans-unseeded-random-state",
        source,
        &[2, 3, 4],
        &fixed,
    );
    let rules =
        RuleSet::from_selectors(&["tslearn/kmeans-unseeded-random-state".to_owned()], &[]).unwrap();
    for path in [
        "a/tests/km.py",
        "test_cluster.py",
        "a/km_test.py",
        "conftest.py",
    ] {
        assert!(
            xpx::check_source(source, Path::new(path), &rules)
                .diagnostics
                .is_empty()
        );
    }
}

#[test]
fn scaler_inverse_per_timeseries() {
    let source = r"from tslearn.preprocessing import TimeSeriesScalerMeanVariance, TimeSeriesScalerMinMax as MM
scaler = TimeSeriesScalerMeanVariance().fit(X_train)
restored = scaler.inverse_transform(scaled)
MM(per_timeseries=True).fit(X).inverse_transform(y)
mm = MM()
mm.inverse_transform(y)
MM(**kwargs).fit(X).inverse_transform(y)
MM(per_timeseries=flag).inverse_transform(y)
other = MM()
other = unknown()
other.inverse_transform(y)
";
    let fixed = source
        .replace("MeanVariance()", "MeanVariance(per_timeseries=False)")
        .replace("per_timeseries=True", "per_timeseries=False")
        .replace("mm = MM()", "mm = MM(per_timeseries=False)");
    check(
        "tslearn/scaler-inverse-per-timeseries",
        source,
        &[3, 4, 6],
        &fixed,
    );
}

#[test]
fn soft_dtw_negative_gamma() {
    let source = r"from tslearn.metrics import soft_dtw_normalized
from tslearn.barycenters import softdtw_barycenter as center
from tslearn.metrics import SoftDTWLossPyTorch
score = soft_dtw_normalized(s1, s2, gamma=-1.0)
center(X,gamma=-(2))
SoftDTWLossPyTorch(gamma=-0.25)
center(X,gamma=0)
other.soft_dtw(X,gamma=-3)
";
    let fixed = source
        .replace("gamma=-1.0", "gamma=1.0")
        .replace("gamma=-(2)", "gamma=(2)")
        .replace("gamma=-0.25", "gamma=0.25");
    check(
        "tslearn/soft-dtw-negative-gamma",
        source,
        &[4, 5, 6],
        &fixed,
    );
}

#[test]
fn audit9c_tslearn_positional_arguments() {
    let scaler_src = "\
from tslearn.preprocessing import TimeSeriesScalerMinMax, TimeSeriesScalerMeanVariance
TimeSeriesScalerMinMax((0, 1), False).fit(X).inverse_transform(Y)
TimeSeriesScalerMinMax((0, 1), True).fit(X).inverse_transform(Y)
TimeSeriesScalerMeanVariance(0.0, 1.0, False).fit(X).inverse_transform(Y)
";
    let scaler_fixed = scaler_src.replace("(0, 1), True", "(0, 1), False");
    check(
        "tslearn/scaler-inverse-per-timeseries",
        scaler_src,
        &[3],
        &scaler_fixed,
    );

    let km_src = "\
from tslearn.clustering import KShape, TimeSeriesKMeans
KShape(3, 100, 1e-6, 1, False, 42)
TimeSeriesKMeans(3)
";
    let km_fixed = km_src.replace("TimeSeriesKMeans(3)", "TimeSeriesKMeans(3, random_state=0)");
    check(
        "tslearn/kmeans-unseeded-random-state",
        km_src,
        &[3],
        &km_fixed,
    );
}
