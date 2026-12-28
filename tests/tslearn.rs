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
