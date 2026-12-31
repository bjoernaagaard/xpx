pub mod client_session_in_loop;
pub mod unclosed_client_session;

use ruff_python_ast::{Expr, ExprCall, Stmt};

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::ambiguous_class_binding;

pub const RULES: &[&RuleMeta] = &[
    &unclosed_client_session::RULE,
    &client_session_in_loop::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    if checker.is_rule_enabled(&unclosed_client_session::RULE) {
        unclosed_client_session::check_assignment(checker, stmt);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    match call.func.as_ref() {
        Expr::Attribute(attr) if attr.attr.as_str() != "ClientSession" => return,
        Expr::Attribute(_) | Expr::Name(_) => {}
        _ => return,
    }
    let unclosed_reported = checker.is_rule_enabled(&unclosed_client_session::RULE)
        && (unclosed_client_session::check(checker, call)
            || unclosed_client_session::is_unclosed_assignment(checker, call));
    if !unclosed_reported && checker.is_rule_enabled(&client_session_in_loop::RULE) {
        client_session_in_loop::check(checker, call);
    }
}

pub(super) fn is_client_session(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_aiohttp_symbol(checker, expr, |segments| {
        matches!(
            segments,
            ["aiohttp", "ClientSession"] | ["aiohttp", "client", "ClientSession"]
        )
    })
}

pub(super) fn is_aiohttp_connector(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_aiohttp_symbol(checker, expr, |segments| {
        matches!(
            segments,
            [
                "aiohttp",
                "TCPConnector" | "UnixConnector" | "NamedPipeConnector" | "BaseConnector"
            ] | [
                "aiohttp",
                "connector",
                "TCPConnector" | "UnixConnector" | "NamedPipeConnector" | "BaseConnector"
            ]
        )
    })
}

fn is_aiohttp_symbol(
    checker: &Checker<'_>,
    expr: &Expr,
    matches_segments: impl FnOnce(&[&str]) -> bool,
) -> bool {
    let sem = checker.semantic();
    if !sem
        .resolve_qualified_name(expr)
        .is_some_and(|qname| matches_segments(qname.segments()))
    {
        return false;
    }
    let Some((head, scope)) = expr_head_name(expr).zip(checker.eager_head_binding_scope(expr))
    else {
        return false;
    };
    !has_class_scope_name_collision(sem, &head.id)
        && !ambiguous_class_binding(checker, expr)
        && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        && checker.resolves_unambiguously_to_module(expr, "aiohttp")
}
