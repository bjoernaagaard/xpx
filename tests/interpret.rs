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

#[test]
fn ebm_monotonize_with_interactions_detects_and_sets_interactions_zero() {
    let source = r#"from interpret.glassbox import ExplainableBoostingClassifier, ExplainableBoostingRegressor

def cases(X_train, y_train, **kwargs):
    e1 = ExplainableBoostingRegressor(random_state=0).fit(X_train, y_train)
    e1.monotonize(0, increasing=True)

    e2 = ExplainableBoostingClassifier(interactions=3, random_state=0)
    e2.fit(X_train, y_train)
    e2.monotonize(0, increasing=False)

    e3 = ExplainableBoostingRegressor()
    e3 = e3.fit(X_train, y_train)
    e3.monotonize(0)

    ok1 = ExplainableBoostingRegressor(interactions=0).fit(X_train, y_train)
    ok1.monotonize(0)
    ok2 = ExplainableBoostingRegressor(interactions=0.0).fit(X_train, y_train)
    ok2.monotonize(0)
    ok3 = ExplainableBoostingRegressor(interactions=None).fit(X_train, y_train)
    ok3.monotonize(0)
    ok4 = ExplainableBoostingRegressor(interactions=[]).fit(X_train, y_train)
    ok4.monotonize(0)
    ok5 = ExplainableBoostingRegressor(interactions="0x").fit(X_train, y_train)
    ok5.monotonize(0)
    ok6 = ExplainableBoostingClassifier(interactions=3, exclude=[(0, 1)]).fit(X_train, y_train)
    ok6.monotonize(0)
    ok7 = ExplainableBoostingRegressor(**kwargs).fit(X_train, y_train)
    ok7.monotonize(0)
"#;
    let diags = check("ebm-monotonize-with-interactions", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(
        "e1 = ExplainableBoostingRegressor(random_state=0, interactions=0).fit(X_train, y_train)"
    ));
    assert!(fixed.contains("e2 = ExplainableBoostingClassifier(interactions=0, random_state=0)"));
    assert!(fixed.contains("e3 = ExplainableBoostingRegressor(interactions=0)"));
    assert!(check("ebm-monotonize-with-interactions", &fixed).is_empty());
}

#[test]
fn ebm_unseeded_random_state_removes_none_and_ignores_dp_ebms() {
    let source = r"from interpret.glassbox import ExplainableBoostingClassifier, ExplainableBoostingRegressor
from interpret.privacy import DPExplainableBoostingClassifier

a = ExplainableBoostingClassifier(random_state=None)
b = ExplainableBoostingRegressor(interactions=0, random_state=None)
ok1 = ExplainableBoostingRegressor(random_state=0)
ok2 = ExplainableBoostingClassifier()
ok3 = DPExplainableBoostingClassifier(random_state=None)
";
    let diags = check("ebm-unseeded-random-state", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("a = ExplainableBoostingClassifier()"));
    assert!(fixed.contains("b = ExplainableBoostingRegressor(interactions=0)"));
    assert!(check("ebm-unseeded-random-state", &fixed).is_empty());
}

#[test]
fn audit3_interpret_regressions() {
    // Combined rules editing the same constructor must isolate cleanly across passes.
    let combined = r"from interpret.glassbox import ExplainableBoostingRegressor

m = ExplainableBoostingRegressor(random_state=None)
m.monotonize(0)
";
    let rules = RuleSet::from_selectors(
        &[
            "interpret/ebm-unseeded-random-state".to_string(),
            "interpret/ebm-monotonize-with-interactions".to_string(),
        ],
        &[],
    )
    .unwrap();
    let mut cur = combined.to_string();
    for _ in 0..4 {
        let res = xpx::check_source(&cur, Path::new("ebm.py"), &rules);
        assert!(res.syntax_error.is_none(), "invalid python:\n{cur}");
        let (next, count) = apply_fixes(&cur, &res.diagnostics, true);
        if count == 0 {
            break;
        }
        cur = next;
    }
    let final_res = xpx::check_source(&cur, Path::new("ebm.py"), &rules);
    assert!(final_res.syntax_error.is_none(), "invalid python:\n{cur}");
    assert!(final_res.diagnostics.is_empty(), "remaining: {cur}");
    assert!(cur.contains("ExplainableBoostingRegressor(interactions=0)"));

    // Unrelated receiver must not fire ebm-invalid-monotonize-args.
    let unrelated = r#"from interpret.glassbox import ExplainableBoostingRegressor

other = OtherModel()
other.monotonize(0, increasing="ascending")
"#;
    assert!(check("ebm-invalid-monotonize-args", unrelated).is_empty());

    // Class-local shadowing must not resolve to enclosing function's EBM constructor.
    let class_shadow = r"from interpret.glassbox import ExplainableBoostingRegressor

def run():
    m = ExplainableBoostingRegressor()
    class C:
        m = OtherModel()
        m.monotonize(0)
";
    assert!(check("ebm-monotonize-with-interactions", class_shadow).is_empty());
}
