pub mod json_response_jsonable_encoder;
pub mod lifespan_overrides_event_handlers;

use ruff_python_ast::{Decorator, Expr, ExprCall, Stmt};
use ruff_python_semantic::ScopeKind;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::{ambiguous_class_binding, unique_eager_binding};

pub const RULES: &[&RuleMeta] = &[
    &json_response_jsonable_encoder::RULE,
    &lifespan_overrides_event_handlers::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

fn has_unshadowed_head(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    let Some(head) = expr_head_name(expr) else {
        return false;
    };
    let Some(bid) = sem.resolve_name(head) else {
        return false;
    };
    let scope = sem.binding(bid).scope;
    let eval = checker.evaluation_scope();
    // When inspecting returns from the decorator's scope, the handler's own
    // type parameters are not yet on the checker's active stack.
    if eval != sem.scope_id
        && scope != eval
        && let ScopeKind::Function(func) = sem.scopes[eval].kind
        && let Some(params) = &func.type_params
        && params
            .type_params
            .iter()
            .any(|p| p.name().as_str() == head.id.as_str())
    {
        return false;
    }
    !has_class_scope_name_collision(sem, &head.id)
        && (eval != sem.scope_id || !ambiguous_class_binding(checker, expr))
        && !checker.is_shadowed_by_type_param_in_scope(&head.id, Some(scope), eval, None)
        && sem
            .lookup_symbol_in_scope(&head.id, eval, false)
            .binding_id()
            .is_some_and(|latest| sem.binding(latest).scope == scope)
}

fn resolves_to_fastapi(checker: &Checker<'_>, expr: &Expr) -> bool {
    has_unshadowed_head(checker, expr) && checker.resolves_unambiguously_to_module(expr, "fastapi")
}

fn is_fastapi_app(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    (sem.matches_qualified_name(func, &["fastapi", "FastAPI"])
        || sem.matches_qualified_name(func, &["fastapi", "applications", "FastAPI"]))
        && resolves_to_fastapi(checker, func)
}

fn is_api_router(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    (sem.matches_qualified_name(func, &["fastapi", "APIRouter"])
        || sem.matches_qualified_name(func, &["fastapi", "routing", "APIRouter"]))
        && resolves_to_fastapi(checker, func)
}

fn is_json_response_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    (sem.matches_qualified_name(expr, &["fastapi", "responses", "JSONResponse"])
        || sem.matches_qualified_name(expr, &["starlette", "responses", "JSONResponse"]))
        && has_unshadowed_head(checker, expr)
        && checker.resolves_unambiguously_to_any_module(expr, &["fastapi", "starlette"])
}

fn is_fastapi_or_router_binding(
    checker: &Checker<'_>,
    receiver: &Expr,
    accepts: impl Fn(&ExprCall) -> bool,
) -> bool {
    receiver.is_name_expr()
        && unique_eager_binding(checker, receiver, None).is_some()
        && checker.all_assignments_match(receiver, |rhs| {
            let Expr::Call(ctor) = rhs else { return false };
            (is_fastapi_app(checker, &ctor.func) || is_api_router(checker, &ctor.func))
                && accepts(ctor)
        })
}

fn extract_http_route_decorator(decorator: &Decorator) -> Option<(&ExprCall, &Expr)> {
    let call = decorator.expression.as_call_expr()?;
    let attr = call.func.as_attribute_expr()?;
    matches!(
        attr.attr.as_str(),
        "get" | "post" | "put" | "delete" | "patch" | "options" | "head" | "trace" | "api_route"
    )
    .then_some((call, &attr.value))
}

#[inline]
pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    if let Stmt::FunctionDef(func) = stmt
        && checker.is_rule_enabled(&json_response_jsonable_encoder::RULE)
    {
        json_response_jsonable_encoder::check(checker, func);
    }
}

#[inline]
pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    if checker.is_rule_enabled(&lifespan_overrides_event_handlers::RULE) {
        lifespan_overrides_event_handlers::check(checker, call);
    }
}
