use ruff_python_ast::{Expr, ExprCall, UnaryOp};
use ruff_text_size::Ranged;

use super::{is_httpx_symbol, is_proven_local_class_ctor, is_proven_value};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{in_raises_context, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "httpx/incomplete-timeout-config",
    name: "incomplete-timeout-config",
    pack: Pack::Httpx,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Provide a default timeout or all four timeout phases in httpx.Timeout.",
};

const MISSING_DEFAULT_MSG: &str = "`httpx.Timeout(...)` raises `ValueError` unless a default timeout (such as `5.0` or `None`) or all four of `connect`, `read`, `write`, and `pool` are provided.";
const INSTANCE_OVERRIDE_MSG: &str = "Passing an `httpx.Timeout` instance together with phase overrides raises `AssertionError`. Construct a new `httpx.Timeout` from its individual phases instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let sem = checker.semantic();
    if !checker.is_rule_enabled(&RULE)
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
    {
        return;
    }
    let Some((timeout, phases)) = extract_timeout_args(call) else {
        return;
    };
    if timeout.is_some_and(Expr::is_literal_expr)
        || in_raises_context(checker)
        || !is_timeout_class(checker, &call.func)
    {
        return;
    }
    if timeout.is_none_or(|expr| is_proven_unset_type(checker, expr)) {
        if phases
            .into_iter()
            .any(|phase| phase.is_none_or(|expr| is_proven_unset_type(checker, expr)))
        {
            checker.report(&RULE, call.range(), MISSING_DEFAULT_MSG);
        }
        return;
    }
    if let Some(timeout_expr) = timeout
        && phases
            .into_iter()
            .flatten()
            .any(|expr| is_proven_non_unset_singleton(checker, expr))
        && is_proven_timeout(checker, timeout_expr)
    {
        checker.report(&RULE, call.range(), INSTANCE_OVERRIDE_MSG);
    }
}

fn extract_timeout_args(call: &ExprCall) -> Option<(Option<&Expr>, [Option<&Expr>; 4])> {
    if !lists_every_argument(&call.arguments) || call.arguments.args.len() > 1 {
        return None;
    }
    let mut timeout = call.arguments.args.first();
    let mut phases = [None; 4];
    for kw in &call.arguments.keywords {
        let slot = match kw.arg.as_deref()? {
            "timeout" => &mut timeout,
            "connect" => &mut phases[0],
            "read" => &mut phases[1],
            "write" => &mut phases[2],
            "pool" => &mut phases[3],
            _ => return None,
        };
        if slot.replace(&kw.value).is_some() {
            return None;
        }
    }
    Some((timeout, phases))
}

fn is_timeout_class(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_httpx_symbol(checker, expr, |s| {
        matches!(s, ["httpx", "Timeout"] | ["httpx", "_config", "Timeout"])
    })
}

fn is_fresh_unset_type_call(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr.as_call_expr().is_some_and(|call| {
        call.arguments.is_empty()
            && is_httpx_symbol(checker, &call.func, |s| {
                matches!(s, ["httpx", "_config", "UnsetType"])
            })
    })
}

fn is_proven_unset_type(checker: &Checker<'_>, expr: &Expr) -> bool {
    let is_unset_leaf = |e: &Expr| {
        is_httpx_symbol(checker, e, |s| matches!(s, ["httpx", "_config", "UNSET"]))
            || is_fresh_unset_type_call(checker, e)
    };
    is_proven_value(checker, expr, &is_unset_leaf)
}

fn is_proven_timeout(checker: &Checker<'_>, expr: &Expr) -> bool {
    let is_timeout_leaf = |e: &Expr| {
        is_httpx_symbol(checker, e, |s| {
            matches!(s, ["httpx", "_config", "DEFAULT_TIMEOUT_CONFIG"])
        }) || e.as_call_expr().is_some_and(|ctor| {
            is_timeout_class(checker, &ctor.func)
                || is_proven_local_class_ctor(checker, &ctor.func, true, |base| {
                    is_timeout_class(checker, base)
                })
        })
    };
    is_proven_value(checker, expr, &is_timeout_leaf)
}

fn is_proven_non_unset_singleton(checker: &Checker<'_>, expr: &Expr) -> bool {
    let is_non_unset_leaf = |e: &Expr| {
        e.is_literal_expr()
            || is_numeric_expr(e)
            || is_fresh_unset_type_call(checker, e)
            || matches!(
                e,
                Expr::Tuple(_)
                    | Expr::List(_)
                    | Expr::Dict(_)
                    | Expr::Set(_)
                    | Expr::ListComp(_)
                    | Expr::SetComp(_)
                    | Expr::DictComp(_)
                    | Expr::Generator(_)
                    | Expr::FString(_)
                    | Expr::Lambda(_)
            )
    };
    is_proven_value(checker, expr, &is_non_unset_leaf)
}

fn is_numeric_expr(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_) | Expr::BooleanLiteral(_) => true,
        Expr::UnaryOp(u) if matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) => {
            is_numeric_expr(&u.operand)
        }
        Expr::BinOp(b) => is_numeric_expr(&b.left) && is_numeric_expr(&b.right),
        _ => false,
    }
}
