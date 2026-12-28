use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn skfolio_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid skfolio rule selector")
}

#[test]
fn skfolio_fit_on_holdout_detects_and_reorders_adjacent_split() {
    let source = "\
from sklearn.model_selection import train_test_split
from skfolio.optimization import MeanRisk, RiskBudgeting

def leaky_chained(returns):
    model = MeanRisk().fit(returns)
    train, test = train_test_split(returns, shuffle=False)
    return model.predict(test)

def leaky_separate(returns):
    model = RiskBudgeting()
    model.fit(returns)
    train, test = train_test_split(returns, shuffle=False)
    return model.score(test)

def refit_before_predict(returns):
    model = MeanRisk().fit(returns)
    train, test = train_test_split(returns, shuffle=False)
    model.fit(train)
    return model.predict(test)
";
    let rule_set = skfolio_rules("skfolio/skfolio-fit-on-holdout");
    let res = xpx::check_source(source, Path::new("opt.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![5, 11]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 2);
    let after = xpx::check_source(&fixed, Path::new("opt.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn portfolio_costs_account_for_positional_holdings_and_shadowing() {
    let source = "from skfolio.portfolio import Portfolio as P
import skfolio.optimization as opt
P(r, w, transaction_costs=costs)
P(r, w, old, transaction_costs=costs)
P(r, w, transaction_costs=costs, **options)
P(r, w, management_fees=0.0)
P(r, w, management_fees=[0.1])
def f(P):
    P(r, w, transaction_costs=costs)
opt = other
opt.MeanRisk(management_fees=0.1)
other.Portfolio(r, w, management_fees=0.1)
";
    let rules = skfolio_rules("skfolio/skfolio-cost-periodicity");
    let result = xpx::check_source(source, Path::new("fees.py"), &rules);
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [3, 7]
    );
}

#[test]
fn purge_edits_respect_positional_gaps_and_unpacking() {
    let source = "from skfolio.model_selection import CombinatorialPurgedCV as CV
CV(5, 2, 0, 0)
CV(5, (2),)
CV(5, 2, embargo_size=1)
CV(5, 2, **options)
CV(5, 2, gap)
";
    let rules = skfolio_rules("skfolio/skfolio-cpcv-zero-purge");
    let path = Path::new("cv.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("CV(5, 2, 1, 0)"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn wrap_only_a_single_estimator_with_an_imported_prior() {
    let source = "from skfolio.optimization import MeanRisk as M
from skfolio.prior import EmpiricalPrior
import pytest
M(mu_estimator=mu)
M(mu_estimator=mu, covariance_estimator=cov)
M(mu_estimator=mu, prior_estimator=prior)
def f(EmpiricalPrior):
    M(covariance_estimator=cov)
with pytest.raises(TypeError):
    M(mu_estimator=mu)
    class Demo:
        model = M(mu_estimator=mu)
if cond:
    pass
elif skfolio.__version__ < min_version:
    M(mu_estimator=mu)
";
    let rules = skfolio_rules("skfolio/skfolio-estimator-on-optimizer");
    let path = Path::new("est.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 4);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("M(prior_estimator=EmpiricalPrior(mu_estimator=mu))"));
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn confidence_must_match_the_selected_measure_and_both_penalties_are_fixed() {
    let source = "from skfolio.optimization import MeanRisk as M
from skfolio.measures import RiskMeasure as R
M(l1_coef=-.1, l2_coef=-2)
M(risk_measure=R.CVAR, cvar_beta=1.01)
M(risk_measure=R.CVAR, evar_beta=1.1)
M(risk_measure=other.CVAR, cvar_beta=-1)
M(risk_measure=R.EVAR, evar_beta=0)
M(min_weights=low, max_weights=high)
from skfolio import __version__
if __version__ < min_version:
    def model():
        return M(l1_coef=-2)
with self.assertRaisesRegex(ValueError, pattern):
    M(l2_coef=-1)
";
    let rules = skfolio_rules("skfolio/skfolio-invalid-convex-bounds");
    let path = Path::new("opt.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    assert_eq!(
        result.diagnostics[1].severity,
        xpx::registry::Severity::Warning
    );
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("M(l1_coef=.1, l2_coef=2)"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn enum_edits_require_known_members_and_unshadowed_imports() {
    let source = r#"from skfolio.optimization import MeanRisk, ObjectiveFunction
from skfolio.measures import RiskMeasure
MeanRisk(risk_measure="cVaR", objective_function="maximize_ratio")
MeanRisk(risk_measure="value_at_risk")
def f(RiskMeasure):
    MeanRisk(risk_measure="variance")
"#;
    let rules = skfolio_rules("skfolio/skfolio-string-enum-option");
    let path = Path::new("opt.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 4);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(
        "risk_measure=RiskMeasure.CVAR, objective_function=ObjectiveFunction.MAXIMIZE_RATIO"
    ));
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn explicit_seed_positions_and_numpy_global_state_are_distinct() {
    let source = "from skfolio.distribution import VineCopula
from skfolio.model_selection import MultipleRandomizedCV as CV
from skfolio.optimization import Random
from skfolio.prior import SyntheticData
import numpy as np
np.random.seed(42)
Random()
VineCopula(random_state=None)
SyntheticData()
CV(split, 1, 2, 3, 42)
CV(split, **kwargs)
";
    let rules = skfolio_rules("skfolio/skfolio-unseeded-estimator");
    let path = Path::new("seed.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    assert_eq!(apply_fixes(source, &result.diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("SyntheticData(distribution_estimator=VineCopula(random_state=0))"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}
