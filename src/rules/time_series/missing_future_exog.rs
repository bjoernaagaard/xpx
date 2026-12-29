use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{
    default_columns, forecast_model, fresh_value, keyword_value, resolved, training_frame,
};
use crate::rules::{
    pandas::{lists_every_argument, method_call},
    statsforecast::previous_statement,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "time-series/missing-future-exog",
    name: "missing-future-exog",
    pack: Pack::TimeSeries,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Provide future exogenous rows for each series and date, and check them with get_missing_future.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    if ["X_df", "futr_df", "exog"]
        .iter()
        .any(|key| keyword_value(call, key).is_some())
        || call.arguments.find_argument_value("h", 0).is_none()
    {
        return;
    }
    let input = match call.func.as_attribute_expr().map(|m| m.attr.as_str()) {
        Some("predict") if call.arguments.args.len() <= 1 => ml_training(checker, model),
        Some("forecast") if call.arguments.args.len() <= 2 && default_columns(&call.arguments) => {
            let Some(ctor) = fresh_value(checker, model).and_then(Expr::as_call_expr) else {
                return;
            };
            if !resolved(checker, &ctor.func, &["statsforecast", "StatsForecast"])
                || !lists_every_argument(&ctor.arguments)
            {
                return;
            }
            call.arguments.find_argument_value("df", 1)
        }
        _ => None,
    };
    if let Some(frame) = input.and_then(|data| training_frame(checker, data))
        && frame.time_column == "ds"
        && frame.extra
        && frame.actuals.is_some()
        && frame.ids.is_some()
    {
        checker.report(&RULE, call.range(), RULE.summary);
    }
}

fn ml_training<'a>(checker: &Checker<'a>, model: &Expr) -> Option<&'a Expr> {
    let stmt = previous_statement(checker)?.as_expr_stmt()?;
    let (method, args) = method_call(&stmt.value)?;
    if method.attr.as_str() != "fit"
        || !lists_every_argument(args)
        || !default_columns(args)
        || args.args.len() > 1
        || !args
            .find_keyword("static_features")
            .is_some_and(|k| matches!(&k.value, Expr::List(l) if l.elts.is_empty()))
        || !crate::rules::pandas::is_name(model, &method.value.as_name_expr()?.id)
        || forecast_model(checker, &method.value).is_none()
    {
        return None;
    }
    args.find_argument_value("df", 0)
}
