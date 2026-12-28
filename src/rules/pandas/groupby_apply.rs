use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, ExprLambda};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, is_name, mentions_name, method_call, method_without_arguments, receiver_source,
    report_rewrite, single_index, single_parameter,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-apply",
    name: "groupby-apply",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `agg` or `transform` with named methods instead of a lambda for each group.",
};

/// Check a call to `apply`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(apply) = call.func.as_ref() else {
        return;
    };
    let mut lambdas = call
        .arguments
        .args
        .iter()
        .filter(|argument| argument.is_lambda_expr())
        .peekable();
    if !is_grouped_by_key(&apply.value)
        || lambdas.peek().is_none()
        || lambdas.any(|lambda| any_over_expr(lambda, is_sorted_or_collected))
    {
        return;
    }
    let rewrite = match (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) {
        ([Expr::Lambda(lambda)], []) => named_reduction(checker, call, &apply.value, lambda),
        _ => None,
    };
    report_rewrite(
        checker,
        &RULE,
        call,
        "groupby.apply runs a Python function once per group. Use agg or transform with named \
         methods, df.loc[df.groupby(key)[col].idxmax()] for the row with the largest value, or \
         sums of products for weighted means."
            .to_string(),
        rewrite,
    );
}

/// Returns `true` for `df.groupby("k")`, `df.groupby("k")["a"]` and `df.groupby("k").resample("D")`.
///
/// `df.groupby("k").sum()` is a frame again, and `rolling` calls the function once per window.
fn is_grouped_by_key(receiver: &Expr) -> bool {
    match receiver {
        Expr::Subscript(subscript) => is_grouped_by_key(&subscript.value),
        Expr::Attribute(attr) => is_grouped_by_key(&attr.value),
        Expr::Call(_) => method_call(receiver).is_some_and(|(attr, _)| match attr.attr.as_str() {
            "groupby" => true,
            "resample" => is_grouped_by_key(&attr.value),
            _ => false,
        }),
        _ => false,
    }
}

/// A sort within each group, or a dict, list or text per group, which has no named method.
fn is_sorted_or_collected(expr: &Expr) -> bool {
    method_call(expr).is_some_and(|(attr, _)| {
        matches!(
            attr.attr.as_str(),
            "sort_values" | "to_dict" | "tolist" | "to_list" | "join"
        )
    })
}

/// `lambda g: g.sum()` or `lambda g: g["a"].sum()`.
fn named_reduction<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    grouped: &Expr,
    lambda: &ExprLambda,
) -> Option<Rewrite> {
    let group = single_parameter(lambda)?;
    let (reduced, method) = method_without_arguments(&lambda.body)?;
    if !matches!(
        method,
        "sum"
            | "mean"
            | "median"
            | "min"
            | "max"
            | "std"
            | "var"
            | "count"
            | "nunique"
            | "first"
            | "last"
            | "size"
            | "prod"
    ) {
        return None;
    }
    let receiver = receiver_source(checker, call);
    if is_name(reduced, group) {
        return Some(Rewrite::from(format!("{receiver}.{method}()")));
    }
    let (source, column) = single_index(reduced)?;
    // pandas refuses a second selection, as in `df.groupby("k")["a"]["b"]`.
    (is_name(source, group)
        && matches!(column, Expr::StringLiteral(_) | Expr::FString(_))
        && !mentions_name(column, group)
        && !grouped.is_subscript_expr())
    .then(|| Rewrite::from(format!("{receiver}[{}].{method}()", checker.slice(column))))
}
