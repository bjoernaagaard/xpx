use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("fippy/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("importance.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn shapley_parallel_n_jobs_flags_non_one_and_removes_kwarg() {
    let source = r#"import fippy

def run(explainer, X_val, y_val):
    a = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=-1)
    b = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=2)
    c = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=1)
    d = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)
    return a, b, c, d
"#;
    let diags = check("shapley-parallel-n-jobs", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(
        r#"a = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)"#
    ));
    assert!(fixed.contains(
        r#"b = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)"#
    ));
    assert!(check("shapley-parallel-n-jobs", &fixed).is_empty());
}
