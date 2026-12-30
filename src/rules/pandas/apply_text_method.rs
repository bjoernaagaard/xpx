use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, ValueCallback, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-text-method",
    name: "apply-text-method",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call a text method through `.str` on the whole column instead of once per value.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let Some((method, arguments)) = lambda.method_call() else {
        return;
    };
    // Keyword arguments belong to other types, as in `replace(day=1)` on a date.
    if !is_text_method(method)
        || !arguments.keywords.is_empty()
        || lambda.is_used_in_arguments(arguments)
    {
        return;
    }
    let accessor = format!("{}.str.{method}", receiver_source(checker, site.call));
    let message = format!("Use {accessor}(...) instead of a Python function per value.");
    let rewrite = Rewrite::from(format!("{accessor}{}", checker.slice(arguments)));
    report_rewrite(checker, &RULE, site.call, message, Some(rewrite));
}

/// Text methods that are faster through `.str`. `split` is absent, because the lambda was faster.
fn is_text_method(method: &str) -> bool {
    matches!(
        method,
        "lower"
            | "upper"
            | "strip"
            | "lstrip"
            | "rstrip"
            | "title"
            | "capitalize"
            | "startswith"
            | "endswith"
            | "replace"
            | "zfill"
            | "isdigit"
            | "isnumeric"
            | "isalpha"
    )
}
