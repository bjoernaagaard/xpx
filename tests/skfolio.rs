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
