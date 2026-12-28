use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    check_at(rule, source, "forests.py")
}

fn check_at(rule: &str, source: &str, path: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("quantile_forest/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new(path), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn monotonic_cst_multi_samples_leaf_detects_non_one_and_fixes_to_one() {
    let source = r"import quantile_forest
from quantile_forest import ExtraTreesQuantileRegressor, RandomForestQuantileRegressor

a = RandomForestQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=None, random_state=0)
b = ExtraTreesQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=5, random_state=0)
c = quantile_forest.RandomForestQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=0.5, random_state=0)

# Negative cases
ok1 = RandomForestQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=1, random_state=0)
ok2 = RandomForestQuantileRegressor(monotonic_cst=[1, 0], random_state=0)
ok3 = RandomForestQuantileRegressor(monotonic_cst=None, max_samples_leaf=None, random_state=0)
";
    let diags = check("monotonic-cst-multi-samples-leaf", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(
        "a = RandomForestQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=1, random_state=0)"
    ));
    assert!(fixed.contains(
        "b = ExtraTreesQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=1, random_state=0)"
    ));
    assert!(check("monotonic-cst-multi-samples-leaf", &fixed).is_empty());
}
