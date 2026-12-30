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

#[test]
fn oob_without_bootstrap_covers_random_forest_and_extra_trees_variants() {
    let source = r"import quantile_forest
from quantile_forest import ExtraTreesQuantileRegressor, RandomForestQuantileRegressor

a = RandomForestQuantileRegressor(bootstrap=False, oob_score=True, random_state=0)
b = ExtraTreesQuantileRegressor(oob_score=True, random_state=0)
c = quantile_forest.ExtraTreesQuantileRegressor(bootstrap=False, oob_score=custom_scorer)

# Negative cases
ok1 = RandomForestQuantileRegressor(oob_score=True, random_state=0)
ok2 = RandomForestQuantileRegressor(bootstrap=True, oob_score=True, random_state=0)
ok3 = RandomForestQuantileRegressor(bootstrap=False, oob_score=False, random_state=0)
ok4 = ExtraTreesQuantileRegressor(bootstrap=True, oob_score=True, random_state=0)
ok5 = ExtraTreesQuantileRegressor(oob_score=False, random_state=0)
ok6 = ExtraTreesQuantileRegressor(oob_score=True, **extra_kwargs)
";
    let diags = check("oob-without-bootstrap", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(
        "a = RandomForestQuantileRegressor(bootstrap=True, oob_score=True, random_state=0)"
    ));
    assert!(fixed.contains(
        "b = ExtraTreesQuantileRegressor(oob_score=True, random_state=0, bootstrap=True)"
    ));
    assert!(fixed.contains(
        "c = quantile_forest.ExtraTreesQuantileRegressor(bootstrap=True, oob_score=custom_scorer)"
    ));
    assert!(check("oob-without-bootstrap", &fixed).is_empty());
}

#[test]
fn replacing_bootstrap_preserves_an_adjacent_comment() {
    let source = "from quantile_forest import RandomForestQuantileRegressor as RF\nRF(oob_score=True, bootstrap=False# keep\n)\n";
    let (fixed, _) = apply_fixes(source, &check("oob-without-bootstrap", source), true);
    assert_eq!(fixed, source.replace("False", "True"));
}

#[test]
fn quantile_out_of_range_covers_default_quantiles_predict_score_and_fixes() {
    let source = r#"from quantile_forest import ExtraTreesQuantileRegressor, RandomForestQuantileRegressor

a = RandomForestQuantileRegressor(default_quantiles=50, random_state=0)
b = ExtraTreesQuantileRegressor(default_quantiles=(0, 50, 100), random_state=0)
c = reg.predict(X, quantiles=[10, 50, 90])
d = reg.predict(X, quantiles=-0.1)
e = reg.score(X, y, quantiles=1.5)
f = reg.predict(X, quantiles=150)

# Negative cases
ok1 = RandomForestQuantileRegressor(default_quantiles=[0.0, 0.5, 1.0], random_state=0)
ok2 = reg.predict(X, quantiles=[0.05, 0.5, 0.95])
ok3 = reg.predict(X, quantiles="mean")
ok4 = reg.score(X, y, quantiles=0.5)
ok5 = reg.predict(X, quantiles=[0, 1])
"#;
    let diags = check("quantile-out-of-range", source);
    assert_eq!(diags.len(), 6);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_some());
    assert!(diags[2].fix.is_some());
    assert!(diags[3].fix.is_none());
    assert!(diags[4].fix.is_some());
    assert!(diags[5].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(
        fixed.contains("a = RandomForestQuantileRegressor(default_quantiles=0.5, random_state=0)")
    );
    assert!(fixed.contains(
        "b = ExtraTreesQuantileRegressor(default_quantiles=(0.0, 0.5, 1.0), random_state=0)"
    ));
    assert!(fixed.contains("c = reg.predict(X, quantiles=[0.1, 0.5, 0.9])"));
    assert!(fixed.contains("e = reg.score(X, y, quantiles=0.015)"));
    assert_eq!(check("quantile-out-of-range", &fixed).len(), 2);
}

#[test]
fn unseeded_quantile_forest_fixes_calls_and_respects_test_path_ignores() {
    let source = r"import quantile_forest
from quantile_forest import ExtraTreesQuantileRegressor, RandomForestQuantileRegressor

a = RandomForestQuantileRegressor(n_estimators=200)
b = quantile_forest.ExtraTreesQuantileRegressor()
c = RandomForestQuantileRegressor(n_estimators=50,)

# Negative cases
ok1 = RandomForestQuantileRegressor(random_state=0)
ok2 = RandomForestQuantileRegressor(*args)
ok3 = ExtraTreesQuantileRegressor(**kwargs)
";
    let diags = check("unseeded-quantile-forest", source);
    assert_eq!(diags.len(), 3);
    assert!(
        diags[0]
            .message
            .starts_with("RandomForestQuantileRegressor ")
    );
    assert!(diags[1].message.starts_with("ExtraTreesQuantileRegressor "));

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("a = RandomForestQuantileRegressor(n_estimators=200, random_state=0)"));
    assert!(fixed.contains("b = quantile_forest.ExtraTreesQuantileRegressor(random_state=0)"));
    assert!(fixed.contains("c = RandomForestQuantileRegressor(n_estimators=50, random_state=0)"));
    assert!(check("unseeded-quantile-forest", &fixed).is_empty());

    // Ignored test paths
    for ignored in [
        "tests/test_models.py",
        "pkg/tests/helpers.py",
        "test_forest.py",
        "forest_test.py",
        "conftest.py",
    ] {
        assert!(
            check_at("unseeded-quantile-forest", source, ignored).is_empty(),
            "expected {ignored} to be ignored"
        );
    }
}
