use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{int_value, partition, resolved};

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
    let args = &call.arguments;
    let target = if mape(&call.func) {
        3
    } else if resolved(checker, &call.func, super::EVALUATE)
        && args
            .find_argument_value("metrics", 1)
            .is_some_and(|metrics| match metrics {
                Expr::List(l) => l.elts.iter().any(mape),
                Expr::Tuple(t) => t.elts.iter().any(mape),
                _ => false,
            })
    {
        7
    } else {
        return;
    };
    if args.find_argument_value("target_col", target).is_some() {
        return;
    }
    let Some(actuals) = args
        .find_argument_value("df", 0)
        .and_then(|df| partition(checker, df, Some(1))?.actuals)
    else {
        return;
    };
    let zero = |value: &Expr| {
        int_value(value) == Some(0)
            || matches!(value, Expr::NumberLiteral(n)
            if matches!(n.value, ruff_python_ast::Number::Float(0.0)))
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
