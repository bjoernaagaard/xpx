pub mod client_in_loop;
pub mod deprecated_verify_str;
pub mod ignored_transport_options;
pub mod incomplete_timeout_config;
pub mod invalid_mount_key;

use std::cell::Cell;

use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{BindingKind, ScopeId};

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::{ambiguous_class_binding, unique_eager_binding};

pub const RULES: &[&RuleMeta] = &[
    &client_in_loop::RULE,
    &deprecated_verify_str::RULE,
    &ignored_transport_options::RULE,
    &incomplete_timeout_config::RULE,
    &invalid_mount_key::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

const TRANSPORTS: &[&str] = &[
    "HTTPTransport",
    "AsyncHTTPTransport",
    "MockTransport",
    "ASGITransport",
    "WSGITransport",
    "BaseTransport",
    "AsyncBaseTransport",
];

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let attr = match call.func.as_ref() {
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        Expr::Name(_) => None,
        _ => return,
    };
    if checker.in_loop()
        && attr.is_none_or(|a| matches!(a, "Client" | "AsyncClient") || client_in_loop::is_verb(a))
        && checker.is_rule_enabled(&client_in_loop::RULE)
    {
        client_in_loop::check(checker, call);
    }
    if attr.is_none_or(|a| matches!(a, "Client" | "AsyncClient")) {
        if checker.is_rule_enabled(&ignored_transport_options::RULE) {
            ignored_transport_options::check(checker, call);
        }
        if checker.is_rule_enabled(&invalid_mount_key::RULE) {
            invalid_mount_key::check(checker, call);
        }
    }
    if attr.is_none_or(|a| a == "Timeout")
        && checker.is_rule_enabled(&incomplete_timeout_config::RULE)
    {
        incomplete_timeout_config::check(checker, call);
    }
    if attr.is_none_or(deprecated_verify_str::matches_attr)
        && checker.is_rule_enabled(&deprecated_verify_str::RULE)
    {
        deprecated_verify_str::check(checker, call);
    }
}

pub(super) fn httpx_client_name(checker: &Checker<'_>, expr: &Expr) -> Option<&'static str> {
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let name = match qname.segments() {
        ["httpx", "Client"] | ["httpx", "_client", "Client"] => "Client",
        ["httpx", "AsyncClient"] | ["httpx", "_client", "AsyncClient"] => "AsyncClient",
        _ => return None,
    };
    is_unambiguous_httpx_expr(checker, expr).then_some(name)
}

pub(super) fn is_httpx_transport_class(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_httpx_symbol(checker, expr, |segments| match segments {
        ["httpx", name]
        | [
            "httpx",
            "_transports",
            "default" | "mock" | "asgi" | "wsgi" | "base",
            name,
        ] => TRANSPORTS.contains(name),
        _ => false,
    })
}

pub(super) fn is_httpx_symbol(
    checker: &Checker<'_>,
    expr: &Expr,
    matches_path: impl FnOnce(&[&str]) -> bool,
) -> bool {
    checker
        .semantic()
        .resolve_qualified_name(expr)
        .is_some_and(|qname| matches_path(qname.segments()))
        && is_unambiguous_httpx_expr(checker, expr)
}

pub(super) fn is_proven_value(
    checker: &Checker<'_>,
    expr: &Expr,
    is_leaf: &impl Fn(&Expr) -> bool,
) -> bool {
    fn walk(
        checker: &Checker<'_>,
        expr: &Expr,
        is_leaf: &impl Fn(&Expr) -> bool,
        depth: u8,
        steps: &Cell<u8>,
    ) -> bool {
        let Some(remaining) = steps.get().checked_sub(1) else {
            return false;
        };
        steps.set(remaining);
        if is_leaf(expr) {
            return true;
        }
        match expr {
            Expr::If(if_expr) if depth > 0 => {
                walk(checker, &if_expr.body, is_leaf, depth - 1, steps)
                    && walk(checker, &if_expr.orelse, is_leaf, depth - 1, steps)
            }
            Expr::Named(named) if depth > 0 => {
                walk(checker, &named.value, is_leaf, depth - 1, steps)
            }
            Expr::Name(name) if depth > 0 => {
                let sem = checker.semantic();
                unambiguous_head_scope(checker, expr).is_some_and(|scope| {
                    !sem.scopes[scope].uses_star_imports()
                        && sem
                            .resolve_name(name)
                            .is_some_and(|b| sem.binding(b).scope == scope)
                }) && checker.all_assignments_match(expr, |rhs| {
                    walk(checker, rhs, is_leaf, depth - 1, steps)
                })
            }
            _ => false,
        }
    }
    walk(checker, expr, is_leaf, 4, &Cell::new(32))
}

pub(super) fn is_proven_local_class_ctor(
    checker: &Checker<'_>,
    func: &Expr,
    require_base: bool,
    base_ok: impl Fn(&Expr) -> bool,
) -> bool {
    let Some(bid) = func
        .is_name_expr()
        .then(|| unique_eager_binding(checker, func, None))
        .flatten()
    else {
        return false;
    };
    let sem = checker.semantic();
    let binding = sem.binding(bid);
    let (BindingKind::ClassDefinition(class_scope), Some(Stmt::ClassDef(cls))) =
        (&binding.kind, binding.statement(sem))
    else {
        return false;
    };
    !sem.scopes[binding.scope].uses_star_imports()
        && cls.decorator_list.is_empty()
        && !sem.scopes[*class_scope].has("__new__")
        && !sem.scopes[*class_scope].uses_star_imports()
        && checker.with_eval_scope(binding.scope, || match cls.arguments.as_deref() {
            None => !require_base,
            Some(args) => {
                (!require_base || !args.args.is_empty())
                    && args.keywords.is_empty()
                    && args
                        .args
                        .iter()
                        .all(|base| !base.is_starred_expr() && base_ok(base))
            }
        })
}

pub(super) fn supplied_transport_without_proxy(call: &ExprCall) -> Option<&Expr> {
    let mut transport = None;
    for kw in &call.arguments.keywords {
        match kw.arg.as_deref() {
            None => return None,
            Some("transport") => transport = Some(&kw.value),
            Some("proxy" | "proxies") if !kw.value.is_none_literal_expr() => return None,
            _ => {}
        }
    }
    transport
}

pub(super) fn is_proven_transport(checker: &Checker<'_>, transport: &Expr) -> bool {
    let is_transport_leaf = |expr: &Expr| {
        expr.as_call_expr().is_some_and(|ctor| {
            is_httpx_transport_class(checker, &ctor.func)
                || is_proven_local_class_ctor(checker, &ctor.func, false, |base| {
                    is_httpx_transport_class(checker, base)
                })
        })
    };
    is_proven_value(checker, transport, &is_transport_leaf)
}

pub(super) fn unambiguous_head_scope(checker: &Checker<'_>, expr: &Expr) -> Option<ScopeId> {
    let sem = checker.semantic();
    let (head, scope) = expr_head_name(expr).zip(checker.eager_head_binding_scope(expr))?;
    let eval_scope = checker.evaluation_scope();
    let ok = !has_class_scope_name_collision(sem, &head.id)
        && (eval_scope != sem.scope_id || !ambiguous_class_binding(checker, expr))
        && !checker.is_shadowed_by_type_param_in_scope(&head.id, Some(scope), eval_scope, None)
        && sem
            .lookup_symbol_in_scope(&head.id, eval_scope, false)
            .binding_id()
            .is_some_and(|latest| sem.binding(latest).scope == scope);
    ok.then_some(scope)
}

pub(super) fn is_unambiguous_httpx_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    unambiguous_head_scope(checker, expr).is_some()
        && checker.resolves_unambiguously_to_module(expr, "httpx")
}
