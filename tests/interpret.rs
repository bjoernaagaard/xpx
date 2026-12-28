use std::path::Path;

use xpx::diagnostic::Diagnostic;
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
