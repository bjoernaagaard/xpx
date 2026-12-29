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

#[test]
fn reshape_order_promotes_only_with_a_declared_cvxpy_floor() {
    use ruff_diagnostics::Applicability;
    use xpx::config::Config;
    let src = "import cvxpy as cp
from cvxpy import vec as vector
x = cp.Parameter(3)
x.reshape((3, 1),)
vector(order=(None), X=x)
cp.Constant([1, 2]).flatten()
cp.vec(x, **kw)
cp.vec(x, # order
)
def shadow(vector):
    vector(x)
def reassigned():
    a = cp.Variable(3)
    a = array
    a.flatten()
";
    let rules = cvxpy_rules("cvxpy/implicit-reshape-order");
    let path = Path::new("order.py");
    let config = Config::parse_pyproject_toml(
        "[project]\ndependencies = ['cvxpy>=1.6']\n[tool.xpx]",
        Path::new("."),
        None,
    )
    .unwrap()
    .unwrap();
    for (cfg, safety) in [
        (Config::default(), Applicability::Unsafe),
        (config, Applicability::Safe),
    ] {
        let result = xpx::check_source_with_config(src, path, &rules, &cfg);
        assert_eq!(result.diagnostics.len(), 3);
        assert!(
            result
                .diagnostics
                .iter()
                .all(|d| d.fix.as_ref().unwrap().applicability() == safety)
        );
        let (fixed, count) = apply_fixes(src, &result.diagnostics, true);
        assert_eq!(count, 3);
        assert!(fixed.contains(r#"vector(order=("F"), X=x)"#));
        let after = xpx::check_source(&fixed, path, &rules);
        assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
    }
}

#[test]
fn matrix_product_checks_both_literal_shapes_and_only_replaces_the_operator() {
    let src = "import cvxpy as cp
x = cp.Variable(3)
a = cp.Parameter(shape=(2, 3))
(a) * (x)
a * cp.Variable(2)
a * cp.Variable((3, 1))
a * cp.Variable(n)
cp.Constant([1, 2, 3]) * x
def shadow(cp):
    return cp.Variable(3) * cp.Parameter(3)
";
    let rules = cvxpy_rules("cvxpy/star-matmul");
    let result = xpx::check_source(src, Path::new("product.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    let (fixed, _) = apply_fixes(src, &result.diagnostics, true);
    assert_eq!(fixed, src.replace("(a) * (x)", "(a) @ (x)"));
}

#[test]
fn dense_identity_requires_a_real_vector_and_matching_numpy_size() {
    let src = "import cvxpy as cp
from cvxpy import quad_form as q
from numpy import identity as eye
x = cp.Variable(3)
cp.quad_form(x, eye(3))
q(x, eye(3))
q(x, eye(2))
q(cp.Variable(3, complex=True), eye(3))
q(x, eye(3, dtype=float))
def shadow(eye):
    return q(cp.Variable(3), eye(3))
def branch(flag):
    if flag:
        y = cp.Variable(3)
    return cp.quad_form(y, eye(3))
";
    let rules = cvxpy_rules("cvxpy/dense-identity-quad-form");
    let path = Path::new("quad.py");
    let result = xpx::check_source(src, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (safe, count) = apply_fixes(src, &result.diagnostics, false);
    assert_eq!(count, 1);
    assert_eq!(
        safe,
        src.replace("cp.quad_form(x, eye(3))", "cp.sum_squares(x)")
    );
    let (fixed, count) = apply_fixes(src, &result.diagnostics, true);
    assert_eq!(count, 2);
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn constraint_mutation_distinguishes_direct_writes_and_list_copies() {
    let src = "import cvxpy as cp
p = cp.Problem(obj)
p.constraints.append(x >= 1)
p.constraints[0] = x <= 2
del p.constraints[:]
saved = p.constraints
saved.clear()
last = p.constraints.pop()
def replaced():
    p = cp.Problem(obj)
    p = other
    p.constraints.clear()
";
    let rules = cvxpy_rules("cvxpy/mutate-problem-constraints");
    let path = Path::new("problem.py");
    let result = xpx::check_source(src, path, &rules);
    assert_eq!(result.diagnostics.len(), 3);
    let (fixed, count) = apply_fixes(src, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("p = cp.Problem(p.objective, [*p.constraints, (x >= 1)])"));
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn solve_truth_tests_exclude_values_assert_messages_and_shadowed_bool() {
    let src = "from cvxpy import Problem as Model
p = Model(obj)
if not (p.solve(verbose=True)):
    pass
elif p.solve():
    pass
while p.solve():
    break
bool(not p.solve())
x = 1 if p.solve() else 0
assert x, p.solve()
assert p.solve() > 0
def shadow(bool):
    q = Model(obj)
    return bool(q.solve())
";
    let rules = cvxpy_rules("cvxpy/solve-result-as-status");
    let path = Path::new("solve.py");
    let result = xpx::check_source(src, path, &rules);
    assert_eq!(result.diagnostics.len(), 5);
    let (fixed, count) = apply_fixes(src, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("p.solve(verbose=True)\nif not (p.status == \"optimal\"):"));
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn cvxpy_constructors_respect_class_bindings_inside_functions() {
    let source = "import cvxpy as cp
import numpy as np
def f():
    x = cp.Variable(3)
    a = cp.Parameter((2, 3))
    p = cp.Problem(cp.Minimize(0))
    class C:
        x = np.ones((2, 3))
        a = other_a()
        p = Other()
        y = x.flatten()
        z = cp.quad_form(x, np.eye(3))
        w = a * x
        p.constraints.append(1)
        if p.solve():
            pass
";
    let result = xpx::check_source(source, Path::new("shadow.py"), &cvxpy_rules("cvxpy"));
    assert!(result.syntax_error.is_none() && result.diagnostics.is_empty());
}

#[test]
fn reshape_order_does_not_insert_conflicting_quotes_in_f_strings() {
    let source = r#"import cvxpy as cp
f"{cp.vec(x)} {cp.reshape(x, (3,), order=None)}"
"#;
    let rules = cvxpy_rules("cvxpy/implicit-reshape-order");
    let result = xpx::check_source(source, Path::new("format.py"), &rules);
    assert_eq!(result.diagnostics.len(), 2);
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn conditional_class_bindings_can_fall_back_to_numpy() {
    let source = "import cvxpy as cp
import numpy as np
from numpy import reshape
x = np.arange(6).reshape(2, 3)
class Conditional:
    if flag:
        x = cp.Variable((2, 3))
        from cvxpy import reshape
        import cvxpy as lib
    y = x.flatten()
    z = reshape(x, (3, 2))
    w = lib.Variable(3).flatten()
class Known:
    import cvxpy as lib
    x = lib.Variable((2, 3))
    y = x.flatten()
    z = lib.reshape(x, (3, 2))
def nested():
    from cvxpy import reshape
    class SameStatement:
        reshape = reshape(x, (3, 2))
    class Later:
        y = reshape(x, (3, 2))
        reshape = None
    class AnnotationOnly:
        reshape: object
        y = reshape(x, (3, 2))
";
    let rules = cvxpy_rules("cvxpy/implicit-reshape-order");
    let result = xpx::check_source(source, Path::new("conditional.py"), &rules);
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [16, 17]
    );
}
