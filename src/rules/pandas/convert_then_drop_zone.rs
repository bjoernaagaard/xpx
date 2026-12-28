use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, method_call, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/convert-then-drop-zone",
    name: "convert-then-drop-zone",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Convert to UTC and drop the time zone with one `tz_convert(None)`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(localize) = call.func.as_ref() else {
        return;
    };
    let ([Expr::NoneLiteral(_)], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let localized = date_accessor(&localize.value);
    let Some((convert, arguments)) = method_call(localized.unwrap_or(&localize.value)) else {
        return;
    };
    let ([Expr::StringLiteral(zone)], []) = (arguments.args.as_ref(), arguments.keywords.as_ref())
    else {
        return;
    };
    // After `s.dt.tz_convert("UTC")`, a `tz_localize` without `.dt` changes the index of `s`.
    if convert.attr.as_str() != "tz_convert"
        || !matches!(zone.value.to_str(), "UTC" | "utc")
        || localized.is_some() != date_accessor(&convert.value).is_some()
    {
        return;
    }

    let message = format!(
        "tz_convert(None) converts to UTC and drops the time zone in one call. Write \
         {}.tz_convert(None).",
        checker.slice(value_range(checker, convert))
    );
    let replaced = TextRange::new(arguments.start(), call.end());
    // `(s.tz_convert("UTC")).tz_localize(None)` would lose the closing parenthesis.
    let is_plain = call.start() == convert.start();
    let fix = (is_plain && !has_comment(checker, replaced))
        .then(|| Fix::safe_edit(Edit::range_replacement("(None)".to_string(), replaced)));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// `series` in `series.dt`.
fn date_accessor(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::Attribute(attr) if attr.attr.as_str() == "dt" => Some(&attr.value),
        _ => None,
    }
}
