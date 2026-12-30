use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;
use crate::rules::utilsforecast::utilsforecast_callable;

pub static RULE: RuleMeta = RuleMeta {
    id: "utilsforecast/mase-without-train-df",
    name: "mase-without-train-df",
    pack: Pack::Utilsforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "UtilsForecast evaluate with mase requires train_df.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !lists_every_argument(&call.arguments) {
        return;
    }

    if call.arguments.args.len() >= 4 {
        return;
    }
    if let Some(kw) = call.arguments.find_keyword("train_df")
        && !matches!(kw.value, Expr::NoneLiteral(_))
    {
        return;
    }

    let Some(metrics) = call.arguments.find_argument_value("metrics", 1) else {
        return;
    };
    let elts = match metrics {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        _ => return,
    };
    if !elts.iter().any(|elt| references_mase(checker, elt)) {
        return;
    }

    let message = "UtilsForecast needs training history to compute the seasonal scale for MASE. Pass the pre-forecast observations as train_df and bind the metric's seasonality if needed.";
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        None,
        Evidence::note(metrics.range(), "Metric sequence references MASE"),
    );
}

fn references_mase<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if utilsforecast_callable(checker, expr) == Some("mase") {
        return true;
    }
    let Expr::Call(partial_call) = expr else {
        return false;
    };
    if !is_functools_partial(checker, &partial_call.func) {
        return false;
    }
    partial_call
        .arguments
        .args
        .first()
        .is_some_and(|first| utilsforecast_callable(checker, first) == Some("mase"))
}

fn is_functools_partial(checker: &Checker<'_>, func: &Expr) -> bool {
    if !checker.resolves_unambiguously_to_module(func, "functools") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(func)
        .is_some_and(|q| q.segments() == ["functools", "partial"])
}
