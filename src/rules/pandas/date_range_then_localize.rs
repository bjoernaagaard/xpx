use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, has_comment, has_trailing_comma, is_pandas_function, lists_every_argument,
    method_suffix_range, range_in_parent,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/date-range-then-localize",
    name: "date-range-then-localize",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Give `date_range` the time zone with `tz=` instead of a later `tz_localize`.",
};

/// Check a call to `tz_localize`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(localize) = call.func.as_ref() else {
        return;
    };
    let (Expr::Call(range), [zone], []) = (
        localize.value.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    if zone.is_none_literal_expr()
        || zone.is_starred_expr()
        || !is_pandas_function(checker, &range.func, "date_range")
        || range.arguments.find_argument("tz", 4).is_some()
        || has_trailing_comma(checker, &range.arguments)
        || has_trailing_comma(checker, &call.arguments)
        || has_comment(checker, call.range())
    {
        return;
    }
    let argument = format!(
        "tz={}",
        checker.slice(range_in_parent(checker, zone, (&call.arguments).into()))
    );
    // `f(zone := "UTC")` and unparenthesized generators are invalid after `tz=`.
    let fix = (lists_every_argument(&range.arguments)
        && !zone.is_named_expr()
        && !matches!(zone, Expr::Generator(generator) if !generator.parenthesized))
    .then(|| {
        let localized = method_suffix_range(checker, call)?;
        add_argument(checker, range, &argument, localized)
    })
    .flatten();
    let message = format!(
        "date_range takes tz=, which steps over a daylight saving change where tz_localize \
         raises. Write {}({}, {argument}).",
        checker.slice(range.func.as_ref()),
        checker.slice(range.arguments.inner_range())
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
