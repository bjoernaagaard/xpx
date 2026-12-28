use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_integer_literal, range_in_parent};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/row-window-on-uneven-times",
    name: "row-window-on-uneven-times",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Pass a time span to `rolling` when `on=` names a time column.",
};

/// Check `df.rolling(7, on="day")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let arguments = &call.arguments;
    let Some(on) = arguments
        .find_keyword("on")
        .filter(|on| !on.value.is_none_literal_expr())
    else {
        return;
    };
    if !arguments
        .find_argument_value("window", 0)
        .is_some_and(is_integer_literal)
    {
        return;
    }
    let column = checker.slice(range_in_parent(checker, &on.value, on.into()));
    let message = format!(
        "on={column} names the time column, but a window given as a number counts rows. On days \
         with gaps, rolling(3, on=\"day\") summed three rows that reached back 8 days and gave \
         14.0, where rolling(\"3D\", on=\"day\") gave 8.0 for the last 3 days. Pass the span as an \
         offset, as in rolling(\"7D\", on={column})."
    );
    checker.report(&RULE, call.range(), message);
}
