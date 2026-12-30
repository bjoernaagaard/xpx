use ruff_python_ast::Expr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, can_write_receiver, column_expression, is_column,
    is_elementwise, receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-recomputes-aggregate",
    name: "apply-recomputes-aggregate",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute an aggregate once instead of again for every row inside a lambda.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let Some(aggregate) = find_column_aggregate(lambda) else {
        return;
    };
    let aggregate = checker.slice(aggregate);
    let column = receiver_source(checker, site.call);
    let message = format!(
        "This lambda computes {aggregate} again for every row. Compute it once and use it on the \
         whole column, as in {column} - {aggregate}."
    );
    let has_excluded = any_over_expr(lambda.body, |expr| {
        expr.is_if_expr()
            || (!lambda.mentions_parameter(expr)
                && !is_column_aggregate(expr)
                && matches!(
                    expr,
                    Expr::Call(_)
                        | Expr::Named(_)
                        | Expr::Yield(_)
                        | Expr::YieldFrom(_)
                        | Expr::Await(_)
                ))
    });
    let rewrite = (matches!(lambda.body, Expr::BinOp(_) | Expr::Compare(_))
        && !has_excluded
        && is_elementwise(checker, lambda.body, lambda, &|expr| {
            lambda.is_parameter(expr)
        }))
    .then(|| lambda.body_on_column(checker, column))
    .filter(|(_, uses)| can_write_receiver(site.receiver, *uses))
    .map(|(text, _)| Rewrite::from(column_expression(checker, site.call, lambda.body, text)));
    report_rewrite(checker, &RULE, site.call, message, rewrite);
}

/// The first `df["b"].mean()` in the body that does not read the row's own value.
fn find_column_aggregate(lambda: ValueLambda<'_>) -> Option<TextRange> {
    let mut found = None;
    any_over_expr(lambda.body, |expr| {
        if is_column_aggregate(expr) && !lambda.mentions_parameter(expr) {
            found = Some(expr.range());
        }
        found.is_some()
    });
    found
}

fn is_column_aggregate(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    call.arguments.is_empty()
        && is_column(&attr.value)
        && matches!(
            attr.attr.as_str(),
            "mean" | "median" | "sum" | "min" | "max" | "std" | "var" | "count" | "nunique"
        )
}
