use ruff_python_ast::helpers::{any_over_expr, side_effect};
use ruff_python_ast::{CmpOp, Expr};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, can_write_receiver, column_expression, is_elementwise,
    report_rewrite, substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-date-expression",
    name: "apply-date-expression",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare or compute with date parts through `.dt` on the whole column.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let dates = site.date_accessor(checker);
    let message = match lambda.body {
        Expr::Compare(compare)
            if compare
                .operands
                .iter()
                .any(|operand| date_part(operand, lambda).is_some()) =>
        {
            format!(
                "This reads a date part and compares it once per value in Python. Compare the \
                 whole column through .dt, as in {dates}.weekday >= 5."
            )
        }
        Expr::BinOp(_)
            if any_over_expr(lambda.body, |expr| part_attribute(expr, lambda).is_some()) =>
        {
            format!(
                "This computes with date parts once per value in Python. Compute on whole columns \
                 through .dt, as in {dates}.hour * 60 + {dates}.minute."
            )
        }
        _ => return,
    };
    let rewrite = rewrite_date_parts(checker, site, lambda, &dates);
    report_rewrite(checker, &RULE, site.call, message, rewrite);
}

fn rewrite_date_parts<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
    dates: &str,
) -> Option<Rewrite> {
    if let Expr::Compare(compare) = lambda.body
        && let ([CmpOp::In], [value, values]) = (compare.ops.as_ref(), compare.operands.as_ref())
    {
        let part = accessor_part(value, lambda)?;
        return (!lambda.mentions_parameter(values)
            && side_effect(values, |id| checker.semantic().has_builtin_binding(id)).is_absent())
        .then(|| Rewrite::from(format!("{dates}.{part}.isin({})", checker.slice(values))));
    }
    if any_over_expr(lambda.body, |expr| {
        !lambda.mentions_parameter(expr)
            && !side_effect(expr, |id| checker.semantic().has_builtin_binding(id)).is_absent()
    }) || !is_elementwise(checker, lambda.body, lambda, &|expr| {
        accessor_part(expr, lambda).is_some()
    }) {
        return None;
    }
    let (text, uses) = substitute(checker, lambda.body, |expr| {
        accessor_part(expr, lambda).map(|part| format!("{dates}.{part}"))
    });
    can_write_receiver(site.receiver, uses)
        .then(|| Rewrite::from(column_expression(checker, site.call, lambda.body, text)))
}

/// A date part that `.dt` has under the same name. `isoweekday` has no such accessor.
fn accessor_part<'e>(expr: &'e Expr, lambda: ValueLambda<'_>) -> Option<&'e str> {
    date_part(expr, lambda).filter(|part| *part != "isoweekday")
}

/// The part that `v.year` or `v.weekday()` reads.
fn date_part<'e>(expr: &'e Expr, lambda: ValueLambda<'_>) -> Option<&'e str> {
    match expr {
        Expr::Call(call) if call.arguments.is_empty() => part_attribute(&call.func, lambda),
        _ => part_attribute(expr, lambda),
    }
}

fn part_attribute<'e>(expr: &'e Expr, lambda: ValueLambda<'_>) -> Option<&'e str> {
    let Expr::Attribute(attr) = expr else {
        return None;
    };
    let part = attr.attr.as_str();
    (lambda.is_parameter(&attr.value)
        && matches!(
            part,
            "year"
                | "month"
                | "day"
                | "hour"
                | "minute"
                | "second"
                | "microsecond"
                | "quarter"
                | "dayofweek"
                | "day_of_week"
                | "dayofyear"
                | "day_of_year"
                | "weekday"
                | "isoweekday"
                | "days_in_month"
        ))
    .then_some(part)
}
