use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, Operator, Stmt, StmtAssign, StmtWhile};
use ruff_text_size::Ranged;

use super::{binary, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/bracket-doubling-loop",
    name: "bracket-doubling-loop",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Bracket roots with bracket_root instead of a doubling loop.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &StmtWhile) {
    let mut updates = Updates::default();
    updates.visit_body(&stmt.body);

    if let Some(high) = updates.scaled.iter().find(|(high, factor)| {
        super::two(checker, factor) && condition_calls_with(&stmt.test, high)
    }) {
        let high = checker.slice(high.0);
        checker.report(
            &RULE,
            stmt.range(),
            format!(
                "This loop doubles {high} until the function changes sign, to bracket a root. \
                 scipy.optimize.elementwise.bracket_root grows the bracket, reports success, \
                 and works on arrays."
            ),
        );
    }
    if let Some((low, high)) = updates
        .assigned
        .iter()
        .find_map(|assign| doubled_distance(checker, assign))
    {
        let (low, high) = (checker.slice(low), checker.slice(high));
        checker.report(
            &RULE,
            stmt.range(),
            format!(
                "This loop doubles the distance from {low} to {high} wherever the function has \
                 not changed sign, to bracket roots element by element. \
                 scipy.optimize.elementwise.bracket_root does this for arrays and reports success."
            ),
        );
    }
}

/// The updates in a loop body, without those in nested functions and classes.
#[derive(Default)]
struct Updates<'a> {
    scaled: Vec<(&'a Expr, &'a Expr)>,
    assigned: Vec<&'a StmtAssign>,
}

impl<'a> StatementVisitor<'a> for Updates<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::AugAssign(aug) if aug.op == Operator::Mult => {
                self.scaled.push((&aug.target, &aug.value));
            }
            Stmt::Assign(assign) => self.assigned.push(assign),
            _ => walk_stmt(self, stmt),
        }
    }
}

// The spec wants the call inside the condition: `f(hi) < 0` is a sign test, but a bare `f(hi)` is not.
fn condition_calls_with(test: &Expr, high: &Expr) -> bool {
    any_over_expr(test, |expr| {
        matches!(expr, Expr::Call(call) if call.range() != test.range()
            && call
                .arguments
                .iter_source_order()
                .any(|arg| any_over_expr(arg.value(), |part| same(part, high))))
    })
}

/// Match `high = np.where(mask, 2.0 * high - low, high)` and return `low` and `high`.
fn doubled_distance<'a>(
    checker: &Checker<'_>,
    assign: &'a StmtAssign,
) -> Option<(&'a Expr, &'a Expr)> {
    let Expr::Call(call) = &*assign.value else {
        return None;
    };
    let [_, grown, high] = &*call.arguments.args else {
        return None;
    };
    let (doubled, low) = binary(grown, Operator::Sub)?;
    let (factor, base) = binary(doubled, Operator::Mult)?;
    (call.arguments.keywords.is_empty()
        && checker.slice(factor) == "2.0"
        && same(base, high)
        && assign.targets.iter().any(|target| same(target, high))
        && super::module_member(checker, &call.func, "numpy", "where"))
    .then_some((low, high))
}
