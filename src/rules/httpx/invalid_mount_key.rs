use ruff_python_ast::{Expr, ExprCall, ExprStringLiteral};
use ruff_text_size::Ranged;

use super::httpx_client_name;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{in_raises_context, keyword_value};

pub static RULE: RuleMeta = RuleMeta {
    id: "httpx/invalid-mount-key",
    name: "invalid-mount-key",
    pack: Pack::Httpx,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Use full URL scheme patterns in httpx Client mounts keys.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    if !checker.is_rule_enabled(&RULE)
        || !call.arguments.args.is_empty()
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
    {
        return;
    }
    let Some(Expr::Dict(dict)) = keyword_value(call, "mounts") else {
        return;
    };
    if !dict
        .items
        .iter()
        .any(|item| invalid_key(item.key.as_ref()).is_some())
    {
        return;
    }
    if in_raises_context(checker) || httpx_client_name(checker, &call.func).is_none() {
        return;
    }
    for item in &dict.items {
        if let Some((key, raw)) = invalid_key(item.key.as_ref()) {
            checker.report(
                &RULE,
                key.range(),
                format!(
                    "`httpx` mount key `{raw:?}` raises `ValueError` because it lacks a URL scheme prefix. Use a scheme pattern such as `\"http://\"`, `\"https://\"`, or `\"all://example.com\"`."
                ),
            );
        }
    }
}

fn invalid_key(key: Option<&Expr>) -> Option<(&ExprStringLiteral, &str)> {
    let Some(Expr::StringLiteral(literal)) = key else {
        return None;
    };
    let raw = literal.value.to_str();
    (!raw.is_empty() && !raw.contains(':')).then_some((literal, raw))
}
