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
        || keyword_value(call, "target_col").is_some()
    {
        return;
    }
    let Some(input) = call.arguments.find_argument_value("df", 0) else {
        return;
    };
    let Some(data) = frame(checker, split_input(checker, input, 1).unwrap_or(input)) else {
        return;
    };
    let zero = |value: &Expr| {
        int_value(value) == Some(0)
            || matches!(value, Expr::NumberLiteral(n)
            if matches!(n.value, ruff_python_ast::Number::Float(0.0)))
    };
    if let Some(actuals) = data.actuals
        && (actuals.iter().any(zero)
            || checker
                .config()
                .workflow
                .as_ref()
                .is_some_and(|w| w.intermittent))
    {
        checker.report(&RULE, call.range(), RULE.summary);
    }
}
