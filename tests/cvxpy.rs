use std::path::Path;

use xpx::registry::RuleSet;

fn cvxpy_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid cvxpy rule selector")
}

#[test]
fn constraint_unit_mismatch_detects_direct_mismatched_tags_only() {
    let source = "\
import cvxpy as cp

def cases():
    usd = cp.Variable(name='exposure [USD]')
    eur = cp.Parameter(name='cap [EUR]')
    frac = cp.Variable(name='weight [fraction]')
    pct = cp.Parameter(name='limit [percent]')
    unknown_a = cp.Variable(name='foo [customA]')
    unknown_b = cp.Parameter(name='bar [customB]')
    usd2 = cp.Parameter(name='budget [USD]')

    cp.Problem(cp.Minimize(usd), [usd <= eur])
    cp.Problem(cp.Minimize(frac), [frac <= pct])
    cp.Problem(cp.Minimize(usd), [usd <= 1.1 * eur])
    cp.Problem(cp.Minimize(usd), [usd <= usd2])
    cp.Problem(cp.Minimize(unknown_a), [unknown_a <= unknown_b])
";
    let rule_set = cvxpy_rules("cvxpy/constraint-unit-mismatch");
    let res = xpx::check_source(source, Path::new("units.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![12, 13]);
}
