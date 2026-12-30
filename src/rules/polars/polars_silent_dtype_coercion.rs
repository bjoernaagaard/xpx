use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::is_polars;

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-silent-dtype-coercion",
    name: "polars-silent-dtype-coercion",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid `.cast(..., strict=False)` which silently replaces invalid values with nulls.",
};

const MESSAGE: &str =
    "Check invalid values before casting so they are not silently replaced with nulls.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if attr.attr.as_str() != "cast" {
        return;
    }
    let Some(strict_kw) = call.arguments.find_keyword("strict") else {
        return;
    };
    if !matches!(strict_kw.value, Expr::BooleanLiteral(ref lit) if !lit.value) {
        return;
    }
    let is_polars_receiver = |expr: &Expr| {
        matches!(expr, Expr::Call(receiver) if ["col", "Series", "DataFrame", "LazyFrame"]
            .iter().any(|member| is_polars(checker, &receiver.func, member)))
    };
    if !is_polars_receiver(&attr.value)
        && !checker.all_assignments_match(&attr.value, is_polars_receiver)
    {
        return;
    }

    if let Some(edit) = remove_keyword_argument(
        &call.arguments,
        strict_kw,
        checker.tokens(),
        checker.source(),
    ) {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
