use super::is_problem;
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use crate::rules::pandas::builtin_argument;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, UnaryOp, stmt_if::if_elif_branches};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/solve-result-as-status",
    name: "solve-result-as-status",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "CVXPY Problem.solve() returns the objective value. Check Problem.status after solving.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, problem: &'a Expr) {
    if !is_problem(checker, problem) {
        return;
    }
    if let Some(test) = truth_test(checker, call) {
        let stmt = checker.semantic().current_statement();
        // Hoisting a solve out of an elif or a loop changes when it runs.
        let fix = if matches!(stmt, Stmt::If(branch) if branch.test.range() == test) {
            check_status(checker, stmt, call, problem)
        } else {
            None
        };
        checker.report_fact(
            &RULE,
            call.range(),
            RULE.summary,
            fix,
            Evidence::note(
                checker.receiver_origin(problem),
                "Receiver originates from cvxpy.Problem",
            ),
        );
    }
}

fn truth_test(checker: &Checker<'_>, call: &ExprCall) -> Option<ruff_text_size::TextRange> {
    let semantic = checker.semantic();
    let mut test = call.range();
    let mut parents = semantic.current_expressions().skip(1).peekable();
    while let Some(Expr::UnaryOp(op)) = parents.peek()
        && op.op == UnaryOp::Not
    {
        test = op.range();
        parents.next();
    }
    let stmt = semantic.current_statement();
    let truth_test = match parents.next() {
        Some(Expr::If(cond)) => cond.test.range() == test,
        Some(parent @ Expr::Call(_)) => {
            builtin_argument(checker, parent, "bool").is_some_and(|arg| arg.range() == test)
        }
        Some(_) => false,
        None => match stmt {
            Stmt::If(branch) => if_elif_branches(branch).any(|arm| arm.test.range() == test),
            Stmt::While(loop_) => loop_.test.range() == test,
            Stmt::Assert(assertion) => assertion.test.range() == test,
            _ => false,
        },
    };
    truth_test.then_some(test)
}

fn check_status(
    checker: &Checker<'_>,
    stmt: &Stmt,
    call: &ExprCall,
    problem: &Expr,
) -> Option<Fix> {
    if !problem.is_name_expr()
        || checker.locator().line_index(call.start()) != checker.locator().line_index(call.end())
    {
        return None;
    }
    let indent = own_line_indentation(checker, stmt)?;
    let newline = checker.stylist().line_ending().as_str();
    let solve = Edit::insertion(
        format!("{}{newline}{indent}", checker.slice(call)),
        stmt.start(),
    );
    let status = Edit::range_replacement(
        format!(r#"{}.status == "optimal""#, checker.slice(problem)),
        call.range(),
    );
    Some(Fix::unsafe_edits(solve, [status]))
}
