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

#[test]
fn deprecated_return_inferencedata_false_covers_all_callees() {
    let source = r"import pymc as pm
from pymc import find_MAP, sample_posterior_predictive, sample_prior_predictive, sample_smc

a = pm.sample(draws=1000, random_seed=0, return_inferencedata=False)
b = sample_prior_predictive(draws=100, return_inferencedata=False, random_seed=0)
c = sample_posterior_predictive(a, return_inferencedata=False, random_seed=0)
d = sample_smc(draws=100, return_inferencedata=False, random_seed=0)
e = find_MAP(return_inferencedata=False)
ok = pm.sample(draws=1000, random_seed=0, return_inferencedata=True)
";
    let diags = check("deprecated-return-inferencedata-false", source);
    assert_eq!(diags.len(), 5);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 5);
    assert!(fixed.contains("a = pm.sample(draws=1000, random_seed=0, return_inferencedata=True)"));
    assert!(fixed.contains("e = find_MAP(return_inferencedata=True)"));
    assert!(check("deprecated-return-inferencedata-false", &fixed).is_empty());
}
