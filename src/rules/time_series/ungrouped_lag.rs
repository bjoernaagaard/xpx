use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{forecast_model, int_value, keyword_value, training_frame};

pub static RULE: RuleMeta = RuleMeta {
    id: "time-series/ungrouped-lag",
    name: "ungrouped-lag",
    pack: Pack::TimeSeries,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Sort by series and time, then compute each lag within its own series.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(method) = call.func.as_attribute_expr()
        && method.attr.as_str() == "transform"
        && !matches!(
            call.arguments.args.first().and_then(super::string),
            Some("shift" | "diff")
        )
    {
        return;
    }
    checker.report(&RULE, call.range(), RULE.summary);
}

pub fn forecast<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    if super::default_columns(&call.arguments)
        && call.arguments.args.len() <= 1
        && let Some(ctor) = forecast_model(checker, model)
        && let Some(lags) = keyword_value(ctor, "lags").and_then(Expr::as_list_expr)
        && !lags.elts.is_empty()
        && lags
            .elts
            .iter()
            .all(|n| int_value(n).is_some_and(|n| n > 0))
        && let Some(input) = call.arguments.find_argument_value("df", 0)
        && let Some(frame) = training_frame(checker, input)
        && frame.time_column == "ds"
        && frame.panel()
        && frame.sorted != Some(super::Order::Panel)
        && keyword_value(call, "sort_df")
            .is_none_or(|v| matches!(v,Expr::BooleanLiteral(b) if !b.value))
        && frame.actuals.is_some()
    {
        checker.report(&RULE, ctor.range(), RULE.summary);
    }
}
