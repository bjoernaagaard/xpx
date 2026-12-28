use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_expr, any_over_stmt, is_const_false};
use ruff_python_ast::traversal::{EnclosingSuite, suite};
use ruff_python_ast::{Expr, ExprCall, ExprName, Keyword, Stmt};
use ruff_python_semantic::{ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use super::is_minimize_call;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/reused-algorithm-without-copy",
    name: "reused-algorithm-without-copy",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Build a new algorithm for each run that does not copy it.",
};

/// Check a call of `pymoo.optimize.minimize`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some((algorithm, keyword)) = run_in_place(call) else {
        return;
    };
    let owner = owning_scope(checker, algorithm);
    // A comprehension gives each pass another object, and a lambda gets one as an argument.
    if matches!(
        checker.semantic().scopes[owner].kind,
        ScopeKind::Generator { .. } | ScopeKind::Lambda(_)
    ) {
        return;
    }
    let name = algorithm.id.as_str();
    let message = if follows_run(checker, algorithm, owner) {
        format!(
            "{name} already ran in an earlier minimize with copy_algorithm=False, so this call \
             does not set it up again and returns the earlier result. A second call with another \
             problem, (\"n_gen\", 30) and another seed returned the F of the first call, still at \
             generation 11. Build a new algorithm for this run, or drop copy_algorithm=False."
        )
    } else if is_repeated_by_loop(checker, call, algorithm, owner) {
        format!(
            "This loop runs {name} again with copy_algorithm=False, so from the second pass on \
             minimize does not set it up and returns the result of the first pass. A second call \
             with another problem, (\"n_gen\", 30) and another seed returned the F of the first \
             call, still at generation 11. Build the algorithm inside the loop, or drop \
             copy_algorithm=False."
        )
    } else {
        return;
    };
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "True".to_owned(),
        keyword.value.range(),
    ));
    checker.report_with_fix(&RULE, keyword.range(), message, fix);
}

/// The named algorithm of a call with `copy_algorithm=False`, and that keyword.
fn run_in_place(call: &ExprCall) -> Option<(&ExprName, &Keyword)> {
    let keyword = call
        .arguments
        .find_keyword("copy_algorithm")
        .filter(|keyword| is_const_false(&keyword.value))?;
    let algorithm = call.arguments.find_argument_value("algorithm", 1)?;
    Some((algorithm.as_name_expr()?, keyword))
}

/// Returns `true` if an earlier statement of the same block ran the object that `algorithm` holds.
fn follows_run(checker: &Checker<'_>, algorithm: &ExprName, owner: ScopeId) -> bool {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    let block = match semantic.current_statement_parent() {
        Some(parent) => suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    let Some(block) = block.filter(|_| is_simple(stmt)) else {
        return false;
    };
    let position = block.partition_point(|sibling| sibling.start() < stmt.start());
    block[..position]
        .iter()
        .rev()
        .take_while(|sibling| !changes_algorithm(checker, sibling, algorithm, owner))
        .any(|sibling| is_simple(sibling) && runs_algorithm(checker, sibling, algorithm, owner))
}

fn is_simple(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Expr(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::AugAssign(_)
    )
}

fn runs_algorithm(
    checker: &Checker<'_>,
    stmt: &Stmt,
    algorithm: &ExprName,
    owner: ScopeId,
) -> bool {
    any_over_stmt(stmt, |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        run_in_place(call).is_some_and(|(other, _)| {
            other.id == algorithm.id && owning_scope(checker, other) == owner
        }) && is_minimize_call(checker, call)
    })
}

/// Returns `true` if a loop around the call never gives the name another algorithm.
fn is_repeated_by_loop(
    checker: &Checker<'_>,
    call: &ExprCall,
    algorithm: &ExprName,
    owner: ScopeId,
) -> bool {
    let semantic = checker.semantic();
    // A `return` ends the loop.
    if semantic.current_statement().is_return_stmt() {
        return false;
    }
    let is_in = |body: &[Stmt]| {
        body.iter()
            .any(|stmt| stmt.range().contains_range(call.range()))
    };
    semantic
        .current_statements()
        .take_while(|stmt| !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
        .any(|stmt| {
            let is_repeated = match stmt {
                Stmt::For(block) => is_in(&block.body),
                Stmt::While(block) => {
                    is_in(&block.body) || block.test.range().contains_range(call.range())
                }
                _ => false,
            };
            is_repeated && !changes_algorithm(checker, stmt, algorithm, owner)
        })
}

/// Returns `true` if the statement binds the name again, or sets an attribute of the algorithm,
/// as code does that continues a run.
fn changes_algorithm(
    checker: &Checker<'_>,
    stmt: &Stmt,
    algorithm: &ExprName,
    owner: ScopeId,
) -> bool {
    let semantic = checker.semantic();
    semantic.scopes[owner]
        .get_all(algorithm.id.as_str())
        .any(|id| stmt.range().contains_range(semantic.binding(id).range))
        || any_over_stmt(stmt, |expr| {
            matches!(expr, Expr::Attribute(target) if target.ctx.is_store()
            && any_over_expr(
                &target.value,
                |expr| matches!(expr, Expr::Name(name) if name.id == algorithm.id),
            ))
        })
}

/// The scope that binds the name.
fn owning_scope(checker: &Checker<'_>, name: &ExprName) -> ScopeId {
    let semantic = checker.semantic();
    semantic
        .resolve_name(name)
        .map_or(semantic.scope_id, |id| semantic.binding(id).scope)
}
