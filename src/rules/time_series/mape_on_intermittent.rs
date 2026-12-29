use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{frame, int_value, keyword_value, resolved, split_input};

pub static RULE: RuleMeta = RuleMeta {
    id: "time-series/mape-on-intermittent",
    name: "mape-on-intermittent",
    pack: Pack::TimeSeries,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use MASE, MAE, or RMSSE when intermittent demand can have zero actuals.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let mape = |expr: &Expr| resolved(checker, expr, &["utilsforecast", "losses", "mape"]);
    if !(mape(&call.func)
        || resolved(
            checker,
            &call.func,
            &["utilsforecast", "evaluation", "evaluate"],
        ) && call
            .arguments
            .find_argument_value("metrics", 1)
            .and_then(Expr::as_list_expr)
            .is_some_and(|l| l.elts.iter().any(mape)))
        || call
            .arguments
            .find_argument_value("target_col", 2)
            .is_some()
    {
        return;
    }
    let Some(input) = call.arguments.find_argument_value("df", 0) else {
        return;
    };
    let split = split_input(checker, input, 1);
    let Some(data) = frame(
        checker,
        split
            .and_then(|s| s.arguments.args.first())
            .unwrap_or(input),
    ) else {
        return;
    };
    let zero = |value: &Expr| {
        int_value(value) == Some(0)
            || matches!(value, Expr::NumberLiteral(n)
            if matches!(n.value, ruff_python_ast::Number::Float(0.0)))
    };
    let Some(values) = data.actuals else {
        return;
    };
    let actuals = match split {
        None => values,
        Some(call) if data.sorted.is_none() => holdout(call, values).unwrap_or_default(),
        _ => &[],
    };
    if actuals.iter().any(zero)
        || checker
            .config()
            .workflow
            .as_ref()
            .is_some_and(|w| w.intermittent)
    {
        checker.report(&RULE, call.range(), RULE.summary);
    }
}

// Only a known chronological suffix provides evidence about the test rows.
fn holdout<'a>(call: &ExprCall, values: &'a [Expr]) -> Option<&'a [Expr]> {
    if !matches!(keyword_value(call, "shuffle")?, Expr::BooleanLiteral(b) if !b.value)
        || keyword_value(call, "train_size").is_some()
        || keyword_value(call, "stratify").is_some()
    {
        return None;
    }
    let n = match keyword_value(call, "test_size") {
        None => values.len().div_ceil(4),
        Some(size) => usize::try_from(int_value(size)?).ok()?,
    };
    (n < values.len()).then(|| &values[values.len() - n..])
}
