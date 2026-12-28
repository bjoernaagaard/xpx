use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("interpret/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("explain.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn blackbox_background_from_test_checks_explainers_and_name_filters() {
    let source = r"import interpret.blackbox
from interpret.blackbox import LimeTabular, MorrisSensitivity, PartialDependence, ShapKernel

a = LimeTabular(model, X_test)
b = ShapKernel(model, data=X_holdout)
c = MorrisSensitivity(model, xtest_df)
d = interpret.blackbox.PartialDependence(model, data=holdout_set)
ok1 = LimeTabular(model, X_train)
ok2 = ShapKernel(model, data=X_test_bg)
ok3 = PartialDependence(model, X_train_test)
ok4 = MorrisSensitivity(model, X_val)
ok5 = LimeTabular(*args, X_test)
";
    let diags = check("blackbox-background-from-test", source);
    assert_eq!(diags.len(), 4);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}

#[test]
fn ebm_invalid_interactions_checks_negative_large_float_and_strings() {
    let source = r#"import interpret.glassbox
from interpret.glassbox import ExplainableBoostingClassifier, ExplainableBoostingRegressor

a = ExplainableBoostingClassifier(interactions=2.0)
b = ExplainableBoostingRegressor(interactions="auto")
c = interpret.glassbox.ExplainableBoostingClassifier(interactions=-1)
d = ExplainableBoostingRegressor(interactions="5")
ok1 = ExplainableBoostingClassifier(interactions=0)
ok2 = ExplainableBoostingClassifier(interactions=10)
ok3 = ExplainableBoostingClassifier(interactions=0.5)
ok4 = ExplainableBoostingRegressor(interactions="3x")
ok5 = ExplainableBoostingRegressor(interactions=" 2.5X ")
ok6 = ExplainableBoostingClassifier(interactions=[(0, 1)])
"#;
    let diags = check("ebm-invalid-interactions", source);
    assert_eq!(diags.len(), 4);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("a = ExplainableBoostingClassifier(interactions=0)"));
    assert!(fixed.contains("b = ExplainableBoostingRegressor(interactions=0)"));
    assert!(fixed.contains("c = interpret.glassbox.ExplainableBoostingClassifier(interactions=0)"));
    assert!(fixed.contains("d = ExplainableBoostingRegressor(interactions=0)"));
    assert!(check("ebm-invalid-interactions", &fixed).is_empty());
}

#[test]
fn ebm_invalid_monotonize_args_covers_increasing_and_passthrough_variants() {
    let source = r#"from interpret.glassbox import ExplainableBoostingRegressor

def f(ebm):
    ebm.monotonize(0, increasing="ascending", passthrough=1.5)
    ebm.monotonize(0, increasing=-1)
    ebm.monotonize(0, increasing=2)
    ebm.monotonize(0, passthrough=-0.1)
    ebm.monotonize(0, passthrough=2)
    ebm.monotonize(0, increasing="auto", passthrough=0.0)
    ebm.monotonize(0, increasing=True, passthrough=1.0)
    ebm.monotonize(0, increasing=False, passthrough=0.5)
    ebm.monotonize(0, increasing=None, passthrough=1)
    ebm.monotonize(0, increasing=0, passthrough=0)
"#;
    let diags = check("ebm-invalid-monotonize-args", source);
    assert_eq!(diags.len(), 6);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 6);
    assert!(fixed.contains(r#"ebm.monotonize(0, increasing="auto", passthrough=0.0)"#));
    assert!(fixed.contains(r#"ebm.monotonize(0, increasing="auto")"#));
    assert!(fixed.contains("ebm.monotonize(0, passthrough=0.0)"));
    assert!(check("ebm-invalid-monotonize-args", &fixed).is_empty());
}
