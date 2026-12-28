use ruff_python_ast::{Arguments, Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueLambda, grouping_method, lists_every_argument, receiver_source, report_rewrite,
    single_parameter,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-lambda-window",
    name: "groupby-lambda-window",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call `shift`, `cumsum` and similar methods on the groupby instead of in a lambda.",
};

/// Check a call to `transform`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(transform), [Expr::Lambda(lambda)], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    // A resampler and a window lack methods such as `cumsum` and `rank`.
    if !matches!(grouping_method(&transform.value), None | Some("groupby")) {
        return;
    }
    let Some(value) = single_parameter(lambda).map(|parameter| ValueLambda {
        parameter,
        body: &lambda.body,
    }) else {
        return;
    };
    let Some((method, arguments)) = value.method_call() else {
        return;
    };
    if !is_window_method(method)
        || value.is_used_in_arguments(arguments)
        || can_hold_frequency(arguments)
    {
        return;
    }
    let grouped = receiver_source(checker, call);
    let message = format!(
        "Call {grouped}.{method}(...) directly. A lambda in transform runs in Python once per \
         group."
    );
    let rewrite = groupby_takes(method, arguments)
        .then(|| Rewrite::from(format!("{grouped}.{method}{}", checker.slice(arguments))));
    report_rewrite(checker, &RULE, call, message, rewrite);
}

fn is_window_method(method: &str) -> bool {
    matches!(
        method,
        "cummax"
            | "cummin"
            | "shift"
            | "diff"
            | "ffill"
            | "bfill"
            | "rank"
            | "pct_change"
            | "cumsum"
            | "cumprod"
    )
}

/// Returns `true` for `shift(1, freq="D")`, `shift(1, "D")`, `shift(*args)` and similar, because a
/// shift by a frequency moves the index.
fn can_hold_frequency(arguments: &Arguments) -> bool {
    !lists_every_argument(arguments)
        || arguments.find_keyword("freq").is_some()
        || arguments.args.len() > 1
        || matches!(
            arguments.args.first(),
            Some(Expr::StringLiteral(_) | Expr::FString(_))
        )
}

/// Returns `true` if the method of a groupby reads `arguments` like the method of a column.
///
/// The first argument of `Series.rank` and `Series.cumsum` is `axis`, which the groupby methods
/// lack.
fn groupby_takes(method: &str, arguments: &Arguments) -> bool {
    (arguments.args.is_empty() || matches!(method, "shift" | "diff" | "pct_change"))
        && arguments.keywords.iter().all(|keyword| {
            matches!(
                keyword.arg.as_deref(),
                Some(
                    "periods"
                        | "fill_value"
                        | "fill_method"
                        | "limit"
                        | "method"
                        | "ascending"
                        | "na_option"
                        | "pct"
                        | "skipna"
                )
            )
        })
}
