use std::path::Path;
use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("optbinning/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn binning_before_split_variants_and_fix() {
    let rule = "binning-before-split";
    let source = r#"from optbinning import OptimalBinning
from sklearn.model_selection import train_test_split

optb = OptimalBinning(monotonic_trend="ascending").fit(x, y)
x_train, x_test, y_train, y_test = train_test_split(x, y, test_size=0.2, random_state=0)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 1);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        r#"from optbinning import OptimalBinning
from sklearn.model_selection import train_test_split

x_train, x_test, y_train, y_test = train_test_split(x, y, test_size=0.2, random_state=0)
optb = OptimalBinning(monotonic_trend="ascending").fit(x_train, y_train)
"#
    );
    assert!(check(rule, &fixed).is_empty());

    let test_rows = "import optbinning as ob
b = ob.OptimalBinning()
b.fit(x_test, y_test)
b.fit_transform(holdout, y_holdout)
b.fit(x_train, y_train)
b.fit(x_val, y_val)
b.fit(x_test, None)
";
    let diags = check(rule, test_rows);
    assert_eq!(diags.len(), 2);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}

#[test]
fn continuous_binning_woe_metric_variants_and_fix() {
    let rule = "continuous-binning-woe-metric";
    let source = r#"from optbinning import ContinuousOptimalBinning, ContinuousOptimalPWBinning, OptimalBinning

coptb = ContinuousOptimalBinning(monotonic_trend="ascending")
coptb.fit(x_train, y_train)
z1 = coptb.transform(x_val, metric="woe")
z2 = ContinuousOptimalBinning().fit_transform(x_train, y_train, metric="event_rate")
z3 = ContinuousOptimalPWBinning().fit(x_train, y_train).transform(x_val, metric="mean_woe")
ok1 = coptb.transform(x_val, metric="mean")
optb = OptimalBinning().fit(x_train, y_train)
ok2 = optb.transform(x_val, metric="woe")
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 3);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(r#"z1 = coptb.transform(x_val, metric="mean")"#));
    assert!(fixed.contains(
        r#"z2 = ContinuousOptimalBinning().fit_transform(x_train, y_train, metric="mean")"#
    ));
    assert!(fixed.contains(
        r#"z3 = ContinuousOptimalPWBinning().fit(x_train, y_train).transform(x_val, metric="mean")"#
    ));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn invalid_bin_size_variants_and_fixes() {
    let rule = "invalid-bin-size";
    let source = r#"from optbinning import BinningProcess, OptimalBinning

b1 = OptimalBinning(min_prebin_size=5, min_bin_size=0.6)
b2 = OptimalBinning(min_bin_size=0.0)
b3 = OptimalBinning(min_bin_size=-0.05)
b4 = BinningProcess(["x0"], max_bin_size=1.5)
b5 = BinningProcess(["x0"], max_bin_size=0)
b6 = BinningProcess(["x0"], max_bin_size=-0.2)
ok1 = OptimalBinning(min_prebin_size=0.05, min_bin_size=0.5, max_bin_size=1.0)
ok2 = BinningProcess(["x0"], max_bin_size=1)
ok3 = OptimalBinning(min_bin_size=var_size)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 6);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 6);
    assert!(fixed.contains("b1 = OptimalBinning(min_prebin_size=0.05, min_bin_size=0.05)"));
    assert!(fixed.contains("b2 = OptimalBinning(min_bin_size=0.05)"));
    assert!(fixed.contains("b3 = OptimalBinning(min_bin_size=0.05)"));
    assert!(fixed.contains(r#"b4 = BinningProcess(["x0"], max_bin_size=1.0)"#));
    assert!(fixed.contains(r#"b5 = BinningProcess(["x0"], max_bin_size=1.0)"#));
    assert!(fixed.contains(r#"b6 = BinningProcess(["x0"], max_bin_size=1.0)"#));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn invalid_monotonic_trend_rewrites_and_allows_valid() {
    let rule = "invalid-monotonic-trend";
    let source = r#"import optbinning
from optbinning import ContinuousOptimalBinning, MulticlassOptimalBinning, OptimalBinning

b1 = OptimalBinning(monotonic_trend="increasing")
b2 = ContinuousOptimalBinning(monotonic_trend="decreasing")
b3 = optbinning.OptimalBinning(monotonic_trend=1)
b4 = OptimalBinning(monotonic_trend=-1)
b5 = OptimalBinning(monotonic_trend=True)
b6 = OptimalBinning(monotonic_trend="up")
ok1 = OptimalBinning(monotonic_trend="ascending")
ok2 = OptimalBinning(monotonic_trend=None)
ok3 = MulticlassOptimalBinning(monotonic_trend=["ascending", "descending"])
ok4 = OptimalBinning(monotonic_trend=trend_var)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 6);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 6);
    assert!(fixed.contains(r#"b1 = OptimalBinning(monotonic_trend="ascending")"#));
    assert!(fixed.contains(r#"b2 = ContinuousOptimalBinning(monotonic_trend="descending")"#));
    assert!(fixed.contains(r#"b3 = optbinning.OptimalBinning(monotonic_trend="auto")"#));
    assert!(fixed.contains(r#"b4 = OptimalBinning(monotonic_trend="auto")"#));
    assert!(fixed.contains(r#"b5 = OptimalBinning(monotonic_trend="auto")"#));
    assert!(fixed.contains(r#"b6 = OptimalBinning(monotonic_trend="auto")"#));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn scorecard_scaling_config_variants_and_fixes() {
    let rule = "scorecard-scaling-config";
    let source = r#"from optbinning import Scorecard

s1 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pd_odds", scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600})
s2 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pdo_odds")
s3 = Scorecard(binning_process=bp, estimator=clf, scaling_method="min_max", scaling_method_params=None)
s4 = Scorecard(binning_process=bp, estimator=clf, rounding=True)
s5 = Scorecard(binning_process=bp, estimator=clf, rounding=True, scaling_method=None)
ok1 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pdo_odds", scaling_method_params=params, rounding=True)
ok2 = Scorecard(binning_process=bp, estimator=clf, **opts)
ok3 = Scorecard(binning_process=bp, estimator=clf, rounding=False)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 5);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 5);
    assert!(fixed.contains(r#"s1 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pdo_odds", scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600})"#));
    assert!(fixed.contains(r#"s2 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pdo_odds", scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600})"#));
    assert!(fixed.contains(r#"s3 = Scorecard(binning_process=bp, estimator=clf, scaling_method="min_max", scaling_method_params={"min": 300, "max": 850})"#));
    assert!(fixed.contains(r#"s4 = Scorecard(binning_process=bp, estimator=clf, rounding=True, scaling_method="pdo_odds", scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600})"#));
    assert!(fixed.contains(r#"s5 = Scorecard(binning_process=bp, estimator=clf, rounding=True, scaling_method="pdo_odds", scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600})"#));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn user_splits_fixed_requires_user_splits() {
    let rule = "user-splits-fixed-without-user-splits";
    let source = "from optbinning import ContinuousOptimalBinning, OptimalBinning

b1 = OptimalBinning(user_splits_fixed=[True, False])
b2 = ContinuousOptimalBinning(user_splits=None, user_splits_fixed=[True])
ok1 = OptimalBinning(user_splits=[10.0, 25.0], user_splits_fixed=[True, False])
ok2 = OptimalBinning(user_splits_fixed=None)
ok3 = OptimalBinning(user_splits_fixed=[True], **opts)
";
    let diags = check(rule, source);
    assert_eq!(diags.len(), 2);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("b1 = OptimalBinning()"));
    assert!(fixed.contains("b2 = ContinuousOptimalBinning(user_splits=None)"));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn audit4b_binning_before_split_ignores_nested_helper_split() {
    let source = "from optbinning import OptimalBinning
from sklearn.model_selection import train_test_split

ob = OptimalBinning()
ob.fit(X_train, y_train)

def helper(X, y):
    return train_test_split(X, y)
";
    assert!(check("binning-before-split", source).is_empty());
}
