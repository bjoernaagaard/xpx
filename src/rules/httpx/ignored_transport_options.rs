use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{httpx_client_name, is_proven_transport, supplied_transport_without_proxy};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::in_raises_context;

pub static RULE: RuleMeta = RuleMeta {
    id: "httpx/ignored-transport-options",
    name: "ignored-transport-options",
    pack: Pack::Httpx,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Transport options on Client/AsyncClient do not configure a supplied transport.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let sem = checker.semantic();
    if !checker.is_rule_enabled(&RULE)
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
    {
        return;
    }
    let has_option = call.arguments.keywords.iter().any(|kw| {
        kw.arg
            .as_deref()
            .is_some_and(|arg| is_ignored_option(arg, &kw.value))
    });
    let Some(transport) = supplied_transport_without_proxy(call)
        .filter(|_| has_option && !in_raises_context(checker))
    else {
        return;
    };
    let Some(client_name) = httpx_client_name(checker, &call.func) else {
        return;
    };
    if !is_proven_transport(checker, transport) {
        return;
    }
    for kw in &call.arguments.keywords {
        if let Some(arg) = kw.arg.as_deref()
            && is_ignored_option(arg, &kw.value)
        {
            let detail = if arg == "http2" {
                " (though `http2=True` still checks that `h2` is installed)"
            } else {
                ""
            };
            checker.report(
                &RULE,
                kw.range(),
                format!(
                    "`{arg}` on `httpx.{client_name}` does not configure the supplied transport{detail}. Configure the transport directly if it supports this option."
                ),
            );
        }
    }
}

fn is_ignored_option(arg: &str, value: &Expr) -> bool {
    matches!(arg, "verify" | "http1" | "http2" | "limits")
        || (arg == "cert" && !value.is_none_literal_expr())
}
