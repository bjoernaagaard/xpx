use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("glum/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("model.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn deprecated_alphas_param_renames_only_non_cv_regressor() {
    let source = r"import glum
from glum import GeneralizedLinearRegressor, GeneralizedLinearRegressorCV

a = GeneralizedLinearRegressor(alphas=[0.1, 1.0], alpha_search=True)
b = glum.GeneralizedLinearRegressor(alphas=[0.5])
ok1 = GeneralizedLinearRegressor(alpha=[0.1, 1.0], alpha_search=True)
ok2 = GeneralizedLinearRegressor(alpha=0.1, alphas=[0.1, 1.0])
ok3 = GeneralizedLinearRegressorCV(alphas=[0.1, 1.0], cv=5)
";
    let diags = check("deprecated-alphas-param", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 2);
    assert!(fixed.contains("a = GeneralizedLinearRegressor(alpha=[0.1, 1.0], alpha_search=True)"));
    assert!(fixed.contains("b = glum.GeneralizedLinearRegressor(alpha=[0.5])"));
    assert!(check("deprecated-alphas-param", &fixed).is_empty());
}
