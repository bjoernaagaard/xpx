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

#[test]
fn deprecated_root_namespace_rewrites_all_four_submodules() {
    let source = r"import pymc as pm

a = pm.invlogit(x)
b = pm.compute_log_prior(idata)
c = pm.SamplingError
d = pm.floatX(arr)
ok1 = pm.math.invlogit(x)
ok2 = pm.stats.compute_log_prior(idata)
ok3 = pm.exceptions.SamplingError
ok4 = pm.pytensorf.floatX(arr)
";
    let diags = check("deprecated-root-namespace", source);
    assert_eq!(diags.len(), 4);

    let (safe_fixed, safe_count) = apply_fixes(source, &diags, false);
    assert_eq!(safe_count, 2);
    assert!(safe_fixed.contains("a = pm.math.invlogit(x)"));
    assert!(safe_fixed.contains("c = pm.exceptions.SamplingError"));
    assert!(safe_fixed.contains("b = pm.compute_log_prior(idata)"));
    assert!(safe_fixed.contains("d = pm.floatX(arr)"));

    let (all_fixed, all_count) = apply_fixes(source, &diags, true);
    assert_eq!(all_count, 4);
    assert!(all_fixed.contains("b = pm.stats.compute_log_prior(idata)"));
    assert!(all_fixed.contains("d = pm.pytensorf.floatX(arr)"));
    assert!(check("deprecated-root-namespace", &all_fixed).is_empty());
}

#[test]
fn removed_data_container_covers_attributes_and_imports() {
    let source = r#"import pymc as pm
from pymc import MutableData
from pymc.data import ConstantData

x = pm.MutableData("x", X_train)
y = pm.ConstantData("y", y_train)
ok = pm.Data("z", z_train)
"#;
    let diags = check("removed-data-container", source);
    assert_eq!(diags.len(), 4);
    assert!(diags[0].fix.is_none());
    assert!(diags[1].fix.is_none());
    assert!(diags[2].fix.is_some());
    assert!(diags[3].fix.is_some());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"x = pm.Data("x", X_train)"#));
    assert!(fixed.contains(r#"y = pm.Data("y", y_train)"#));
}

#[test]
fn removed_sd_parameter_rewrites_safely_and_skips_sigma_conflict() {
    let source = r#"import pymc as pm
from pymc import HalfNormal
from other import Normal as OtherNormal

a = pm.Normal("beta", mu=0.0, sd=1.0)
b = HalfNormal("noise", sd=1.0)
c = pm.Normal("both", mu=0.0, sd=1.0, sigma=2.0)
d = OtherNormal("x", sd=1.0)
ok = pm.Normal("ok", mu=0.0, sigma=1.0)
"#;
    let diags = check("removed-sd-parameter", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"a = pm.Normal("beta", mu=0.0, sigma=1.0)"#));
    assert!(fixed.contains(r#"b = HalfNormal("noise", sigma=1.0)"#));
    assert!(check("removed-sd-parameter", &fixed).is_empty());
}

#[test]
fn single_chain_or_unchecked_convergence_handles_both_variants() {
    let source = r"import pymc as pm
from pymc import sample_smc

a = pm.sample(draws=1000, chains=1, random_seed=0)
b = pm.sample(draws=1000, chains=0, compute_convergence_checks=False, random_seed=0)
c = sample_smc(draws=500, chains=1, random_seed=0)
ok = pm.sample(draws=1000, chains=4, compute_convergence_checks=True, random_seed=0)
";
    let diags = check("single-chain-or-unchecked-convergence", source);
    assert_eq!(diags.len(), 4);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("a = pm.sample(draws=1000, chains=4, random_seed=0)"));
    assert!(fixed.contains(
        "b = pm.sample(draws=1000, chains=4, compute_convergence_checks=True, random_seed=0)"
    ));
    assert!(fixed.contains("c = sample_smc(draws=500, chains=4, random_seed=0)"));
    assert!(check("single-chain-or-unchecked-convergence", &fixed).is_empty());
}

#[test]
fn unseeded_sampling_covers_all_variants_and_test_ignores() {
    let source = r"import pymc as pm
from pymc import sample_posterior_predictive, sample_prior_predictive, sample_smc

a = pm.sample(draws=1000, tune=400)
b = pm.sample()
c = sample_posterior_predictive(a, random_seed=None)
d = sample_prior_predictive(draws=100, random_seed=(None))
e = sample_smc(draws=100, random_seed=-1)
f = pm.fit(n=10000)
g = pm.draw(x)
ok1 = pm.sample(draws=1000, random_seed=0)
ok2 = pm.sample(**kwargs)
ok3 = pm.sample(*args)
";
    let diags = check("unseeded-sampling", source);
    assert_eq!(diags.len(), 7);
    assert_eq!(diags[0].severity, Severity::Warning);
    assert_eq!(diags[2].severity, Severity::Warning);
    assert_eq!(diags[4].severity, Severity::Error);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 7);
    assert!(fixed.contains("a = pm.sample(draws=1000, tune=400, random_seed=0)"));
    assert!(fixed.contains("b = pm.sample(random_seed=0)"));
    assert!(fixed.contains("c = sample_posterior_predictive(a, random_seed=0)"));
    assert!(fixed.contains("d = sample_prior_predictive(draws=100, random_seed=0)"));
    assert!(fixed.contains("e = sample_smc(draws=100, random_seed=0)"));
    assert!(fixed.contains("f = pm.fit(n=10000, random_seed=0)"));
    assert!(fixed.contains("g = pm.draw(x, random_seed=0)"));
    assert!(check("unseeded-sampling", &fixed).is_empty());

    // Variants 0 and 1 ignore test paths, while variant 2 (random_seed=-1) still reports an error.
    for ignored in [
        "tests/model.py",
        "pkg/tests/sub/model.py",
        "pkg/test_model.py",
        "pkg/model_test.py",
        "pkg/conftest.py",
    ] {
        let test_diags = check_path("unseeded-sampling", ignored, source);
        assert_eq!(
            test_diags.len(),
            1,
            "expected only random_seed=-1 in {ignored}"
        );
        assert_eq!(test_diags[0].severity, Severity::Error);
    }
}

#[test]
fn audit3_pymc_regressions() {
    // Store/Del contexts must not fire deprecated-root-namespace or removed-data-container.
    let store_del = r"import pymc as pm
pm.invlogit = shim
del pm.SamplingError
pm.MutableData = custom_data
";
    assert!(check("deprecated-root-namespace", store_del).is_empty());
    assert!(check("removed-data-container", store_del).is_empty());

    // **kwargs collision withholds safe rename on removed-sd-parameter.
    let splat = r#"import pymc as pm
x = pm.Normal("x", mu=0, sd=1, **{"sigma": 2})
"#;
    let diags = check("removed-sd-parameter", splat);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());
}
