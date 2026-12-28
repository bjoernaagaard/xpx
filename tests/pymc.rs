use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::{RuleSet, Severity};

fn check_path(rule: &str, path: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("pymc/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new(path), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    check_path(rule, "model.py", source)
}

#[test]
fn deprecated_nuts_sampler_kwargs_variants_and_fixes() {
    let source = r#"import pymc as pm

a = pm.sample(nuts_sampler="nutpie", nuts_sampler_kwargs={"backend": "jax"}, random_seed=0)
b = pm.sample(nuts={"backend": "numba"}, nuts_sampler_kwargs={"backend": "jax"}, random_seed=0)
ok = pm.sample(nuts_sampler="nutpie", nuts={"backend": "jax"}, random_seed=0)
"#;
    let diags = check("deprecated-nuts-sampler-kwargs", source);
    assert_eq!(diags.len(), 2);
    assert_eq!(diags[0].severity, Severity::Warning);
    assert_eq!(diags[1].severity, Severity::Error);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(
        r#"a = pm.sample(nuts_sampler="nutpie", nuts={"backend": "jax"}, random_seed=0)"#
    ));
    assert!(fixed.contains(r#"b = pm.sample(nuts={"backend": "numba"}, random_seed=0)"#));
    assert!(check("deprecated-nuts-sampler-kwargs", &fixed).is_empty());
}
