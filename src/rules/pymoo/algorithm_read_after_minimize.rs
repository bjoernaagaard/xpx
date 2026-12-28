use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::traversal::{EnclosingSuite, suite};
use ruff_python_ast::{Expr, ExprAttribute, ExprName, Stmt};
use ruff_python_semantic::{BindingKind, ScopeKind};
use ruff_text_size::{Ranged, TextRange};

use super::{has_unpacked_keywords, is_minimize_call};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/algorithm-read-after-minimize",
    name: "algorithm-read-after-minimize",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Read run results from the algorithm that minimize returns, not from the one passed in.",
};

/// A `result = minimize(problem, algorithm, ...)` statement.
struct Run {
    result: String,
    range: TextRange,
}

pub fn check<'a>(checker: &mut Checker<'a>, attribute: &'a ExprAttribute) {
    let member = attribute.attr.as_str();
    if !matches!(
        member,
        "pop" | "opt" | "off" | "n_gen" | "n_iter" | "history" | "callback" | "result"
    ) {
        return;
    }
    let Expr::Name(algorithm) = &*attribute.value else {
        return;
    };
    if !is_read(checker, attribute) {
        return;
    }
    let Some(run) = preceding_run(checker, algorithm) else {
        return;
    };
    if is_bound_again(checker, algorithm, run.range) || is_stepped_by_hand(checker, algorithm) {
        return;
    }
    let name = algorithm.id.as_str();
    let result = run.result;
    let message = format!(
        "minimize ran a deep copy of {name} and left {name} itself untouched, so {name}.{member} \
         holds nothing from the run. After a run of 10 generations, pop, opt and n_gen were None, \
         result() raised TypeError, and the callback had 0 records. Read \
         {result}.algorithm.{member} from the result of minimize."
    );
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        format!("{result}.algorithm"),
        algorithm.range(),
    ));
    checker.report_with_fix(&RULE, attribute.range(), message, fix);
}

/// Returns `true` for a load, and for the target of an augmented assignment, which is also read.
fn is_read(checker: &Checker<'_>, attribute: &ExprAttribute) -> bool {
    attribute.ctx.is_load()
        || matches!(
            checker.semantic().current_statement(),
            Stmt::AugAssign(assign) if assign.target.range() == attribute.range()
        )
}

/// Find the closest run of `algorithm` before the current node, in its block or an enclosing one.
fn preceding_run(checker: &Checker<'_>, algorithm: &ExprName) -> Option<Run> {
    let semantic = checker.semantic();
    // A lambda body runs at another time than the statement around it.
    if semantic.current_expressions().any(Expr::is_lambda_expr) {
        return None;
    }
    let mut statements = semantic.current_statements().peekable();
    while let Some(stmt) = statements.next() {
        if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return None;
        }
        let block = match statements.peek() {
            Some(parent) => suite(stmt, *parent),
            None => EnclosingSuite::new(checker.module_body(), stmt.into()),
        };
        let run = block.and_then(|block| {
            let position = block.partition_point(|sibling| sibling.start() < stmt.start());
            block[..position]
                .iter()
                .rev()
                .find_map(|sibling| run_of(checker, sibling, algorithm.id.as_str()))
        });
        if run.is_some() {
            return run;
        }
    }
    None
}

fn run_of(checker: &Checker<'_>, stmt: &Stmt, algorithm: &str) -> Option<Run> {
    let (target, value) = match stmt {
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [target] => (target, &*assign.value),
            _ => return None,
        },
        Stmt::AnnAssign(assign) => (&*assign.target, assign.value.as_deref()?),
        _ => return None,
    };
    let (Expr::Name(result), Expr::Call(call)) = (target, value) else {
        return None;
    };
    let runs_a_copy = matches!(
        call.arguments.find_positional(1),
        Some(Expr::Name(argument)) if argument.id == algorithm
    ) && call.arguments.find_keyword("copy_algorithm").is_none()
        && !has_unpacked_keywords(&call.arguments)
        && is_minimize_call(checker, call);
    runs_a_copy.then(|| Run {
        result: result.id.to_string(),
        range: stmt.range(),
    })
}

/// Returns `true` if the name can hold another object than the one that `minimize` copied.
fn is_bound_again(checker: &Checker<'_>, algorithm: &ExprName, run: TextRange) -> bool {
    let semantic = checker.semantic();
    let since_the_run = TextRange::new(run.start(), algorithm.start());
    let current_stmt = semantic.current_statement();
    let current_assign_rhs = match current_stmt {
        Stmt::Assign(a) if a.value.range().contains_range(algorithm.range()) => Some(a.range()),
        Stmt::AnnAssign(a)
            if a.value
                .as_deref()
                .is_some_and(|v| v.range().contains_range(algorithm.range())) =>
        {
            Some(a.range())
        }
        _ => None,
    };
    let in_enclosing_loop = |range: TextRange| {
        semantic.current_statements().any(|stmt| {
            matches!(stmt, Stmt::For(_) | Stmt::While(_)) && stmt.range().contains_range(range)
        })
    };
    let in_enclosing_block = |range: TextRange| {
        semantic.current_statements().any(|stmt| {
            matches!(
                stmt,
                Stmt::For(_) | Stmt::While(_) | Stmt::If(_) | Stmt::With(_) | Stmt::Try(_)
            ) && stmt.range().contains_range(range)
        })
    };
    for scope in semantic.current_scopes() {
        let in_comprehension = matches!(scope.kind, ScopeKind::Generator { .. });
        let mut bindings = scope
            .get_all(algorithm.id.as_str())
            .map(|id| semantic.binding(id));
        if bindings.any(|binding| {
            let is_current_lhs = current_assign_rhs.is_some_and(|stmt_range| {
                binding
                    .statement(semantic)
                    .is_some_and(|s| s.range() == stmt_range)
            });
            if is_current_lhs && !in_enclosing_loop(binding.range) {
                return false;
            }
            in_comprehension
                || matches!(binding.kind, BindingKind::NamedExprAssignment)
                || since_the_run.contains_range(binding.range)
                || in_enclosing_block(binding.range)
        }) {
            return true;
        }
        if !in_comprehension {
            break;
        }
    }
    false
}

/// Returns `true` if the file drives an algorithm of this name itself, which fills it in place.
fn is_stepped_by_hand(checker: &Checker<'_>, algorithm: &ExprName) -> bool {
    any_over_body(checker.module_body(), |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        matches!(
            &*call.func,
            Expr::Attribute(method)
                if matches!(
                    method.attr.as_str(),
                    "setup" | "next" | "infill" | "advance" | "ask" | "tell"
                ) && matches!(&*method.value, Expr::Name(name) if name.id == algorithm.id)
        )
    })
}
