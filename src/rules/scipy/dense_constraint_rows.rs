use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::any_over_stmt, traversal};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/dense-constraint-rows",
    name: "dense-constraint-rows",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Build sparse constraint matrices instead of appending dense rows.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt, call: &ExprCall) {
    let [row] = &*call.arguments.args else {
        return;
    };
    if !call.arguments.keywords.is_empty()
        || !matches!(row, Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_))
    {
        return;
    }
    let Some(parent) = checker.semantic().current_statements().nth(1) else {
        return;
    };
    let Some(suite) = traversal::suite(stmt, parent) else {
        return;
    };
    // A nested helper can build the rows for its enclosing function's constraint.
    let Some(function) = checker
        .semantic()
        .current_statements()
        .filter(|s| s.is_function_def_stmt())
        .last()
    else {
        return;
    };
    let prior = &suite[..suite.partition_point(|s| s.start() < stmt.start())];
    if builds_dense_row(checker, prior, row)
        && any_over_stmt(function, |expr| is_linear_constraint(checker, expr))
    {
        checker.report(
            &RULE,
            stmt.range(),
            "Each constraint row is a dense zeros array of every variable with a few entries set. \
             Collect the row, column and value lists and build a sparse scipy.sparse.coo_array \
             for LinearConstraint instead.",
        );
    }
}

fn builds_dense_row(checker: &Checker<'_>, prior: &[Stmt], row: &Expr) -> bool {
    let mut initialized = false;
    let mut written = false;
    for stmt in prior.iter().rev() {
        let Stmt::Assign(assign) = stmt else {
            continue;
        };
        let [target] = &*assign.targets else {
            continue;
        };
        if let Expr::Subscript(sub) = target
            && super::same(&sub.value, row)
        {
            written = true;
        }
        if super::same(target, row)
            && let Expr::Call(zeros) = &*assign.value
            && let Expr::Attribute(attr) = &*zeros.func
            && matches!(&*attr.value, Expr::Name(n) if matches!(n.id.as_str(), "np" | "numpy"))
            && super::module_member(checker, &zeros.func, "numpy", "zeros")
        {
            initialized = true;
        }
        if initialized && written {
            return true;
        }
    }
    false
}

fn is_linear_constraint(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    checker
        .semantic()
        .matches_qualified_name(&call.func, &["scipy", "optimize", "LinearConstraint"])
        && checker.resolves_unambiguously_to_module(&call.func, "scipy")
}
