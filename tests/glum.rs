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

#[test]
fn monotonic_constraints_conflict_covers_ineq_positions_and_l1_ratio() {
    let source = r#"from glum import GeneralizedLinearRegressor, GeneralizedLinearRegressorCV

a = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, A_ineq=A, b_ineq=b)
b = GeneralizedLinearRegressor(A_ineq=A, b_ineq=b, formula="x1 + x2", monotonic_constraints={"x1": "increasing"})
c = GeneralizedLinearRegressorCV(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0.5)
d = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=1)
ok1 = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0)
ok2 = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0.0)
ok3 = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints=None, A_ineq=A, b_ineq=b, l1_ratio=0.5)
ok4 = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, A_ineq=None, b_ineq=None)
"#;
    let diags = check("monotonic-constraints-conflict", source);
    assert_eq!(diags.len(), 4);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains(
        r#"a = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"})"#
    ));
    assert!(fixed.contains(
        r#"b = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"})"#
    ));
    assert!(fixed.contains(
        r#"c = GeneralizedLinearRegressorCV(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0)"#
    ));
    assert!(fixed.contains(
        r#"d = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0)"#
    ));
    assert!(check("monotonic-constraints-conflict", &fixed).is_empty());
}

#[test]
fn monotonic_constraints_without_formula_checks_missing_none_and_splats() {
    let source = r#"from glum import GeneralizedLinearRegressor, GeneralizedLinearRegressorCV

a = GeneralizedLinearRegressor(monotonic_constraints={"age": "increasing"})
b = GeneralizedLinearRegressorCV(monotonic_constraints={"age": "increasing"}, formula=None)
ok1 = GeneralizedLinearRegressor(formula="age + income", monotonic_constraints={"age": "increasing"})
ok2 = GeneralizedLinearRegressor(monotonic_constraints=None)
ok3 = GeneralizedLinearRegressor(monotonic_constraints={"age": "increasing"}, **kwargs)
"#;
    let diags = check("monotonic-constraints-without-formula", source);
    assert_eq!(diags.len(), 2);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}

#[test]
fn removed_newton_cg_solver_rewrites_to_auto() {
    let source = r#"import glum
from glum import GeneralizedLinearRegressor, GeneralizedLinearRegressorCV

a = GeneralizedLinearRegressor(family="poisson", solver="newton-cg")
b = GeneralizedLinearRegressorCV(solver='newton-cg')
c = glum.GeneralizedLinearRegressor(solver="newton-cg")
ok = GeneralizedLinearRegressor(family="poisson", solver="auto")
"#;
    let diags = check("removed-newton-cg-solver", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(r#"a = GeneralizedLinearRegressor(family="poisson", solver="auto")"#));
    assert!(fixed.contains(r#"b = GeneralizedLinearRegressorCV(solver="auto")"#));
    assert!(fixed.contains(r#"c = glum.GeneralizedLinearRegressor(solver="auto")"#));
    assert!(check("removed-newton-cg-solver", &fixed).is_empty());
}

#[test]
fn scale_predictors_without_intercept_rewrites_fit_intercept_to_true() {
    let source = r"from glum import GeneralizedLinearRegressor, GeneralizedLinearRegressorCV

a = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=False)
b = GeneralizedLinearRegressorCV(fit_intercept=False, scale_predictors=True)
ok1 = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=True)
ok2 = GeneralizedLinearRegressor(scale_predictors=False, fit_intercept=False)
ok3 = GeneralizedLinearRegressor(scale_predictors=True)
";
    let diags = check("scale-predictors-without-intercept", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(
        fixed.contains("a = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=True)")
    );
    assert!(
        fixed.contains(
            "b = GeneralizedLinearRegressorCV(fit_intercept=True, scale_predictors=True)"
        )
    );
    assert!(check("scale-predictors-without-intercept", &fixed).is_empty());
}

#[test]
fn tweedie_invalid_power_checks_positional_and_keyword_bounds() {
    let source = r"import glum
from glum import TweedieDistribution, TweedieLink

a = TweedieDistribution(0.5)
b = glum.TweedieLink(power=0.25)
c = TweedieDistribution(power=0.99)
ok1 = TweedieDistribution(0.0)
ok2 = TweedieDistribution(power=1.0)
ok3 = TweedieDistribution(power=1.5)
ok4 = TweedieLink(-0.5)
ok5 = TweedieLink(power=2)
";
    let diags = check("tweedie-invalid-power", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("a = TweedieDistribution(1.5)"));
    assert!(fixed.contains("b = glum.TweedieLink(power=1.5)"));
    assert!(fixed.contains("c = TweedieDistribution(power=1.5)"));
    assert!(check("tweedie-invalid-power", &fixed).is_empty());
}

#[test]
fn audit3_glum_regressions() {
    // Competing same-package imports (CV vs plain) must not authorize rename.
    let competing = r"from glum import GeneralizedLinearRegressorCV as G
if use_plain:
    from glum import GeneralizedLinearRegressor as G
model = G(alphas=[0.1])
";
    assert!(check("deprecated-alphas-param", competing).is_empty());

    // **kwargs splat must withhold safe rename to avoid duplicate keyword failure.
    let splat = r#"from glum import GeneralizedLinearRegressor
model = GeneralizedLinearRegressor(alphas=[0.1], **{"alpha": None})
"#;
    let diags = check("deprecated-alphas-param", splat);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());
}
