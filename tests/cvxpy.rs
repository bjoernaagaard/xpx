use std::path::Path;

use xpx::diagnostic::apply_fixes;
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

#[test]
fn non_dcp_problem_detects_violations_and_skips_qcp_gp() {
    let source = "\
import cvxpy as cp

def bad_sqrt_square():
    x = cp.Variable()
    prob = cp.Problem(cp.Minimize(cp.sqrt(cp.square(x))))
    prob.solve()

def bad_maximize_convex():
    x = cp.Variable()
    cp.Problem(cp.Maximize(cp.square(x))).solve()

def bad_constraint_ineq():
    x = cp.Variable()
    cp.Problem(cp.Minimize(x), [cp.sqrt(x) <= 1]).solve()

def bad_constraint_eq():
    x = cp.Variable()
    cp.Problem(cp.Minimize(x), [cp.square(x) == 1]).solve()

def good_qcp():
    x = cp.Variable()
    prob = cp.Problem(cp.Minimize(cp.sqrt(cp.square(x))))
    prob.solve(qcp=True)

def good_gp():
    x = cp.Variable(pos=True)
    prob = cp.Problem(cp.Minimize(cp.sqrt(cp.square(x))))
    prob.solve(gp=True)

def good_dcp():
    x = cp.Variable()
    cp.Problem(cp.Minimize(cp.square(x)), [cp.square(x) <= 1, cp.sqrt(x) >= 1]).solve()
";
    let rule_set = cvxpy_rules("cvxpy/non-dcp-problem");
    let res = xpx::check_source(source, Path::new("dcp.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![5, 10, 14, 18]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("cp.Minimize(cp.abs(x))"));
}

#[test]
fn unchecked_solver_status_tracks_problem_and_owned_vars_with_fix() {
    let source = "\
import cvxpy as cp

def unchecked_var():
    x = cp.Variable()
    prob = cp.Problem(cp.Minimize(cp.abs(x)))
    prob.solve()
    return x.value

def checked_status():
    x = cp.Variable()
    prob = cp.Problem(cp.Minimize(cp.abs(x)))
    prob.solve()
    assert prob.status == cp.OPTIMAL
    return x.value

def rebound_before_use():
    x = cp.Variable()
    prob = cp.Problem(cp.Minimize(cp.abs(x)))
    prob.solve()
    prob = cp.Problem(cp.Minimize(x))
    return prob.value

def control_flow_stop(flag):
    x = cp.Variable()
    prob = cp.Problem(cp.Minimize(cp.abs(x)))
    prob.solve()
    if flag:
        return None
    return prob.value
";
    let rule_set = cvxpy_rules("cvxpy/unchecked-solver-status");
    let res = xpx::check_source(source, Path::new("status.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![6]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 1);
    let after = xpx::check_source(&fixed, Path::new("status.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}
