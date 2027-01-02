use ruff_python_ast::{Comprehension, Expr, Stmt};
use ruff_python_semantic::ScopeId;
use ruff_text_size::Ranged;

use super::is_elementtree_element;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/elementtree-truth-value",
    name: "elementtree-truth-value",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Test explicitly whether an ElementTree element exists or has children.",
};

pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::If(branch) => {
            check(checker, &branch.test);
            for test in branch
                .elif_else_clauses
                .iter()
                .filter_map(|clause| clause.test.as_ref())
            {
                check(checker, test);
            }
        }
        Stmt::While(loop_stmt) => check(checker, &loop_stmt.test),
        Stmt::Assert(assertion) => check(checker, &assertion.test),
        _ => {}
    }
}

pub fn check_branch(checker: &mut Checker<'_>, expr: &Expr) {
    match expr {
        Expr::If(branch) => check(checker, &branch.test),
        Expr::BoolOp(op) => {
            // Short-circuiting tests every operand except the result, even in a value context.
            if let Some((_, tested)) = op.values.split_last() {
                for operand in tested {
                    check(checker, operand);
                }
            }
        }
        _ => {}
    }
}

pub fn check_comprehension(checker: &mut Checker<'_>, expr: &Expr) {
    let generators: &[Comprehension] = match expr {
        Expr::ListComp(comp) => &comp.generators,
        Expr::SetComp(comp) => &comp.generators,
        Expr::DictComp(comp) => &comp.generators,
        Expr::Generator(comp) => &comp.generators,
        _ => return,
    };
    // The expression hook runs before the visitor enters the comprehension's scope.
    if let Some(scope) = checker.scope_id_for_range(expr.range()) {
        for test in generators.iter().flat_map(|generator| &generator.ifs) {
            check_in_scope(checker, test, scope);
        }
    }
}

pub fn check(checker: &mut Checker<'_>, test: &Expr) {
    check_in_scope(checker, test, checker.evaluation_scope());
}

fn check_in_scope(checker: &mut Checker<'_>, mut test: &Expr, scope: ScopeId) {
    // Only the last operand inherits the enclosing test. The BoolOp hook owns the others.
    while let Expr::BoolOp(op) = test {
        let Some(last) = op.values.last() else { return };
        test = last;
    }
    if matches!(test, Expr::Name(_) | Expr::Call(_))
        && checker.with_eval_scope(scope, || is_elementtree_element(checker, test))
    {
        checker.report(
            &RULE,
            test.range(),
            "An Element with no children is False even when it exists (DeprecationWarning). Write `is not None` to test that it was found, or `len(...)` to test for children.",
        );
    }
}
