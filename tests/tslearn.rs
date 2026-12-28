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
