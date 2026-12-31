use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::{GeneratorKind, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::in_raises_context;

pub static RULE: RuleMeta = RuleMeta {
    id: "asyncio/run-in-async",
    name: "run-in-async",
    pack: Pack::Asyncio,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Avoid calling asyncio.run() inside an async def.",
};

const MESSAGE: &str = "asyncio.run cannot start inside a running event loop. Await this coroutine in the current loop.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE)
        || call.arguments.find_argument_value("main", 0).is_none()
        || !in_async_def_body(checker)
        || !is_asyncio_run(checker, &call.func)
        || in_raises_context(checker)
    {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}

fn in_async_def_body(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    if !sem.in_async_context()
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
    {
        return false;
    }
    !sem.current_scopes()
        .take_while(|scope| matches!(scope.kind, ScopeKind::Generator { .. }))
        .any(|scope| {
            matches!(
                scope.kind,
                ScopeKind::Generator {
                    kind: GeneratorKind::Generator,
                    is_async: false,
                }
            )
        })
}

fn is_asyncio_run(checker: &Checker<'_>, func: &Expr) -> bool {
    let Some((head, scope)) = expr_head_name(func).zip(checker.eager_head_binding_scope(func))
    else {
        return false;
    };
    let sem = checker.semantic();
    !has_class_scope_name_collision(sem, &head.id)
        && sem.resolve_qualified_name(func).is_some_and(|qn| {
            matches!(
                qn.segments(),
                ["asyncio", "run"] | ["asyncio", "runners", "run"]
            )
        })
        && checker.resolves_unambiguously_to_module(func, "asyncio")
        && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
}
