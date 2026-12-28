use crate::rules::pandas::{append_argument, lists_every_argument};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;
use std::cell::Cell;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/scaler-inverse-per-timeseries",
    name: "scaler-inverse-per-timeseries",
    pack: Pack::Tslearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require reversible scaling before calling inverse_transform.",
};

const MESSAGE: &str = "TimeSeriesScalerMinMax and TimeSeriesScalerMeanVariance default to per_timeseries=True and raise RuntimeError on inverse_transform(). Pass per_timeseries=False when you need reversible scaling.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let fix = if let Some(constructor) = scaler(checker, receiver) {
        disable_per_timeseries(checker, constructor)
    } else {
        let origin = Cell::new(None);
        let multiple = Cell::new(false);
        if !checker.all_assignments_match(receiver, |rhs| {
            let Some(constructor) = scaler(checker, rhs) else {
                return false;
            };
            if origin.replace(Some(constructor)).is_some() {
                multiple.set(true);
            }
            rhs.end() <= receiver.start()
        }) {
            return;
        }
        // A fix at only one of several possible assignments would be incomplete.
        if multiple.get() {
            None
        } else {
            origin
                .get()
                .and_then(|constructor| disable_per_timeseries(checker, constructor))
        }
    };
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

fn scaler<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    let mut call = expr.as_call_expr()?;
    if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "fit"
    {
        call = attr.value.as_call_expr()?;
    }
    if !matches!(
        super::imported_name(checker, &call.func),
        Some("TimeSeriesScalerMeanVariance" | "TimeSeriesScalerMinMax")
    ) || !lists_every_argument(&call.arguments)
    {
        return None;
    }
    let flag = call.arguments.find_keyword("per_timeseries");
    flag.is_none_or(|kw| kw.value.as_boolean_literal_expr().is_some_and(|b| b.value))
        .then_some(call)
}

fn disable_per_timeseries(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    if let Some(kw) = call.arguments.find_keyword("per_timeseries") {
        Some(Fix::unsafe_edit(Edit::range_replacement(
            "False".to_owned(),
            kw.value.range(),
        )))
    } else {
        append_argument(checker, &call.arguments, "per_timeseries=False")
    }
}
