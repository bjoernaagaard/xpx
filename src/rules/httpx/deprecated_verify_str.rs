use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, Keyword, Stmt};
use ruff_python_semantic::Imported;
use ruff_text_size::{Ranged, TextRange};

use super::{
    is_proven_transport, is_proven_value, is_unambiguous_httpx_expr,
    supplied_transport_without_proxy, unambiguous_head_scope,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{in_raises_context, is_unshadowed_builtin, last_identifier};

pub static RULE: RuleMeta = RuleMeta {
    id: "httpx/deprecated-verify-str",
    name: "deprecated-verify-str",
    pack: Pack::Httpx,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Replace deprecated string verify= path with ssl.create_default_context.",
};

const MESSAGE: &str = "Passing a string path to `verify=` is deprecated in httpx 0.28+ (and silently skips `cert=` in 0.29). Pass `verify=ssl.create_default_context(cafile=...)` for a file or `capath=...` for a directory.";
const POSITIONAL_ATTRS: &[&str] = &["HTTPTransport", "AsyncHTTPTransport", "create_ssl_context"];
const SINGLE_URL_VERBS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options"];

#[derive(Clone, Copy)]
enum VerifyTarget {
    PositionalOrKeyword,
    Client,
    KeywordOnly(usize),
}

pub(super) fn matches_attr(name: &str) -> bool {
    matches!(name, "Client" | "AsyncClient" | "request" | "stream")
        || POSITIONAL_ATTRS.contains(&name)
        || SINGLE_URL_VERBS.contains(&name)
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let sem = checker.semantic();
    if !checker.is_rule_enabled(&RULE)
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
    {
        return;
    }

    let verify_kw = call.arguments.find_keyword("verify");
    if verify_kw.is_none() && !could_pass_positional_verify(call) {
        return;
    }
    let Some(target) = resolve_verify_target(checker, &call.func) else {
        return;
    };
    let Some((verify_expr, span)) = extract_verify_arg(call, verify_kw, target) else {
        return;
    };
    if in_expected_warning_context(checker)
        || !is_proven_str_expr(checker, verify_expr)
        || (matches!(target, VerifyTarget::Client)
            && supplied_transport_without_proxy(call)
                .is_some_and(|transport| is_proven_transport(checker, transport)))
    {
        return;
    }
    checker.report(&RULE, span, MESSAGE);
}

fn could_pass_positional_verify(call: &ExprCall) -> bool {
    let maybe_positional = match call.func.as_ref() {
        Expr::Attribute(attr) => POSITIONAL_ATTRS.contains(&attr.attr.as_str()),
        Expr::Name(_) => true,
        _ => false,
    };
    maybe_positional
        && call
            .arguments
            .args
            .first()
            .is_some_and(|arg| !arg.is_starred_expr())
}

fn resolve_verify_target(checker: &Checker<'_>, func: &Expr) -> Option<VerifyTarget> {
    let qname = checker.semantic().resolve_qualified_name(func)?;
    let target = match qname.segments() {
        ["httpx", name] if POSITIONAL_ATTRS.contains(name) => VerifyTarget::PositionalOrKeyword,
        [
            "httpx",
            "_transports",
            "default",
            "HTTPTransport" | "AsyncHTTPTransport",
        ]
        | ["httpx", "_config", "create_ssl_context"] => VerifyTarget::PositionalOrKeyword,
        ["httpx", "Client" | "AsyncClient"] | ["httpx", "_client", "Client" | "AsyncClient"] => {
            VerifyTarget::Client
        }
        ["httpx", "request" | "stream"] | ["httpx", "_api", "request" | "stream"] => {
            VerifyTarget::KeywordOnly(2)
        }
        ["httpx", verb] | ["httpx", "_api", verb] if SINGLE_URL_VERBS.contains(verb) => {
            VerifyTarget::KeywordOnly(1)
        }
        _ => return None,
    };
    is_unambiguous_httpx_expr(checker, func).then_some(target)
}

fn extract_verify_arg<'a>(
    call: &'a ExprCall,
    verify_kw: Option<&'a Keyword>,
    target: VerifyTarget,
) -> Option<(&'a Expr, TextRange)> {
    match target {
        VerifyTarget::PositionalOrKeyword => {
            let arg0 = call
                .arguments
                .args
                .first()
                .filter(|arg| !arg.is_starred_expr());
            match (verify_kw, arg0) {
                (Some(kw), None) => Some((&kw.value, kw.range())),
                (None, Some(arg)) => Some((arg, arg.range())),
                _ => None,
            }
        }
        VerifyTarget::Client | VerifyTarget::KeywordOnly(_) => {
            let kw = verify_kw?;
            let max_pos = match target {
                VerifyTarget::KeywordOnly(n) => n,
                _ => 0,
            };
            let non_starred = call
                .arguments
                .args
                .iter()
                .filter(|arg| !arg.is_starred_expr())
                .count();
            (non_starred <= max_pos).then_some((&kw.value, kw.range()))
        }
    }
}

fn is_proven_str_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    let is_str_leaf = |e: &Expr| match e {
        Expr::StringLiteral(_) | Expr::FString(_) => true,
        Expr::Call(inner) => is_builtin_str(checker, &inner.func),
        _ => false,
    };
    is_proven_value(checker, expr, &is_str_leaf)
}

fn is_builtin_str(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    if !sem.match_builtin_expr(func, "str") {
        return false;
    }
    if matches!(func, Expr::Name(n) if n.id.as_str() == "str") {
        if is_unshadowed_builtin(checker, "str") {
            return true;
        }
        if sem
            .lookup_symbol_in_scope("str", checker.evaluation_scope(), false)
            .binding_id()
            .and_then(|id| sem.binding(id).as_any_import())
            .is_none_or(|imp| imp.qualified_name().segments() != ["builtins", "str"])
        {
            return false;
        }
    }
    matches!(func, Expr::Name(_) | Expr::Attribute(_))
        && unambiguous_head_scope(checker, func).is_some()
        && checker.resolves_unambiguously_to_module(func, "builtins")
}

fn in_expected_warning_context(checker: &Checker<'_>) -> bool {
    in_raises_context(checker)
        || checker.semantic().current_statements().any(|stmt| {
            matches!(
                stmt,
                Stmt::With(with)
                    if with.items.iter().any(|item| {
                        any_over_expr(&item.context_expr, |expr| {
                            last_identifier(expr) == Some("deprecated_call")
                        })
                    })
            )
        })
}
