use ruff_python_ast::helpers::map_callable;
use ruff_python_ast::{Arguments, Decorator, Expr, StmtFor, StmtFunctionDef};
use ruff_python_semantic::{ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{
    has_keyword_unpacking, int_value, is_unshadowed_builtin, keyword_value, lists_every_argument,
    unique_eager_binding,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "numba/prange-without-parallel",
    name: "prange-without-parallel",
    pack: Pack::Numba,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Explain why `numba.prange` runs serially without `parallel=True`.",
};

/// Cap stacked decorators scanned per loop so pathological decorator chains stay O(N).
const MAX_DECORATORS: usize = 8;

const MSG_RANGE_AND_PARALLEL: &str = "Without parallel compilation prange runs serially like range. Use range for serial code, or enable parallel=True only after checking iteration independence and Numba parallel loop support.";
const MSG_PARALLEL_ONLY: &str = "Without parallel compilation prange runs serially. Enable parallel=True only after checking iteration independence and Numba parallel loop support.";
const MSG_RANGE_AND_STEP: &str = "Without parallel compilation prange runs serially like range. Use range for serial code; Numba parallel compilation only supports a constant prange step of 1.";
const MSG_FACTUAL_STEP: &str = "Without parallel compilation prange runs serially, and Numba parallel compilation only supports a constant prange step of 1.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum JitDecorator {
    Other,
    Serial,
    ParallelOrDeferred,
}

pub fn check(checker: &mut Checker<'_>, for_stmt: &StmtFor) {
    if for_stmt.is_async {
        return;
    }
    let Expr::Call(call) = for_stmt.iter.as_ref() else {
        return;
    };
    let semantic = checker.semantic();
    let func_scope_id = semantic.scope_id;
    let func_scope = semantic.current_scope();
    let ScopeKind::Function(func) = func_scope.kind else {
        return;
    };
    if func.is_async || func.decorator_list.is_empty() || func.decorator_list.len() > MAX_DECORATORS
    {
        return;
    }
    let Some(defining_scope) = semantic.scopes.ancestor_ids(func_scope_id).nth(1) else {
        return;
    };
    if !is_numba_prange(checker, func_scope_id, &call.func) {
        return;
    }
    let mut saw_serial_jit = false;
    for decorator in &func.decorator_list {
        match classify_decorator(checker, func, defining_scope, decorator) {
            JitDecorator::Other => {}
            JitDecorator::Serial => saw_serial_jit = true,
            JitDecorator::ParallelOrDeferred => return,
        }
    }
    if saw_serial_jit {
        let message = match (
            is_unshadowed_builtin(checker, "range"),
            has_unit_or_default_step(&call.arguments),
        ) {
            (true, true) => MSG_RANGE_AND_PARALLEL,
            (false, true) => MSG_PARALLEL_ONLY,
            (true, false) => MSG_RANGE_AND_STEP,
            (false, false) => MSG_FACTUAL_STEP,
        };
        checker.report(&RULE, call.range(), message);
    }
}

fn has_unit_or_default_step(arguments: &Arguments) -> bool {
    lists_every_argument(arguments)
        && arguments.keywords.is_empty()
        && match arguments.args.as_slice() {
            [_] | [_, _] => true,
            [_, _, step] => int_value(step) == Some(1),
            _ => false,
        }
}

fn classify_decorator(
    checker: &Checker<'_>,
    func: &StmtFunctionDef,
    defining_scope: ScopeId,
    decorator: &Decorator,
) -> JitDecorator {
    let callee = map_callable(&decorator.expression);
    if !is_numba_jit(checker, func, defining_scope, callee) {
        return JitDecorator::Other;
    }
    let Expr::Call(call) = &decorator.expression else {
        return JitDecorator::Serial;
    };
    if has_keyword_unpacking(&call.arguments) {
        return JitDecorator::ParallelOrDeferred;
    }
    if let Some(inline) = keyword_value(call, "inline")
        && !matches!(inline, Expr::StringLiteral(s) if s.value.to_str() == "never")
    {
        return JitDecorator::ParallelOrDeferred;
    }
    match keyword_value(call, "parallel") {
        None => JitDecorator::Serial,
        Some(Expr::BooleanLiteral(b)) if !b.value => JitDecorator::Serial,
        Some(_) => JitDecorator::ParallelOrDeferred,
    }
}

fn is_numba_prange(checker: &Checker<'_>, eval_scope: ScopeId, expr: &Expr) -> bool {
    is_unshadowed_numba_expr(checker, eval_scope, expr, None)
        && checker
            .semantic()
            .resolve_qualified_name(expr)
            .is_some_and(|qn| {
                matches!(
                    qn.segments(),
                    ["numba", "prange"] | ["numba", "misc", "special", "prange"]
                )
            })
}

fn is_numba_jit(
    checker: &Checker<'_>,
    func: &StmtFunctionDef,
    defining_scope: ScopeId,
    expr: &Expr,
) -> bool {
    is_unshadowed_numba_expr(checker, defining_scope, expr, Some(func))
        && checker
            .semantic()
            .resolve_qualified_name(expr)
            .is_some_and(|qn| {
                matches!(
                    qn.segments(),
                    ["numba", "jit" | "njit"] | ["numba", "core", "decorators", "jit" | "njit"]
                )
            })
}

fn is_unshadowed_numba_expr(
    checker: &Checker<'_>,
    eval_scope: ScopeId,
    expr: &Expr,
    decorated_func: Option<&StmtFunctionDef>,
) -> bool {
    checker.with_eval_scope(eval_scope, || {
        unique_eager_binding(checker, expr, decorated_func).is_some()
            && checker.resolves_unambiguously_to_module(expr, "numba")
    })
}
