use super::mlforecast_callable;
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{int_value, set_keyword};
use crate::rules::pandas::{is_name, lists_every_argument, method_call};
use crate::rules::statsforecast::previous_statement;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Arguments, Expr, ExprCall, Number, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mlforecast/intervals-without-calibration",
    name: "intervals-without-calibration",
    pack: Pack::Mlforecast,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit MLForecast with prediction_intervals before requesting interval levels.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    let Expr::Name(model) = receiver else { return };
    let Some(level) = call.arguments.find_keyword("level") else {
        return;
    };
    let levels = match &level.value {
        Expr::List(l) => &l.elts,
        Expr::Tuple(t) => &t.elts,
        _ => return,
    };
    if !matches!(levels.first(), Some(Expr::NumberLiteral(n)) if matches!(n.value, Number::Int(_) | Number::Float(_)))
    {
        return;
    }
    let Some(Stmt::Expr(stmt)) = previous_statement(checker) else {
        return;
    };
    let Some((method, fit)) = method_call(&stmt.value) else {
        return;
    };
    if method.attr.as_str() != "fit"
        || !is_name(&method.value, &model.id)
        || crate::rules::cvxpy::ambiguous_class_binding(checker, receiver)
        || !lists_every_argument(fit)
        || fit.args.len() > 1
        || fit
            .find_keyword("prediction_intervals")
            .is_some_and(|kw| !kw.value.is_none_literal_expr())
        || !checker.all_assignments_match(receiver, |rhs| {
            rhs.end() < stmt.start()
                && rhs.as_call_expr().is_some_and(|ctor| {
                    mlforecast_callable(checker, &ctor.func) == Some("MLForecast")
                        && !crate::rules::cvxpy::ambiguous_class_binding(checker, &ctor.func)
                })
        })
    {
        return;
    }
    let fix = calibrate(checker, fit, &call.arguments);
    let message = "This MLForecast fit did not calibrate intervals. Pass prediction_intervals=PredictionIntervals(...) to fit or predict will return only point forecasts.";
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        Evidence::note(
            stmt.value.range(),
            "Preceding fit omits interval calibration",
        ),
    );
}

fn calibrate(checker: &Checker<'_>, fit: &Arguments, predict: &Arguments) -> Option<Fix> {
    let horizon = predict.find_argument_value("h", 0)?;
    if int_value(horizon)? <= 0 || !lists_every_argument(predict) {
        return None;
    }
    let (name, import) = resolve_or_import(
        checker,
        ImportTarget::Member {
            module: "mlforecast.utils",
            member: "PredictionIntervals",
        },
        fit.start(),
    )?;
    let value = format!("{name}(n_windows=2, h={})", checker.slice(horizon));
    let edit = set_keyword(checker, fit, "prediction_intervals", &value)?;
    Some(Fix::unsafe_edits(edit, import))
}
