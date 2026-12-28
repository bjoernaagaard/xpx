use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprLambda, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueLambda, grouping_method, is_pandas_function, method_without_arguments,
    qualified_in, receiver_source, replacement, report_rewrite, single_parameter,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-lambda",
    name: "groupby-lambda",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the name of a reduction, such as `\"max\"`, instead of a function for each group.",
};

/// Check a call to `agg`, `aggregate`, `transform`, `apply` or `pivot_table`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        if is_pandas_function(checker, &call.func, "pivot_table") {
            check_pivot_table(checker, call);
        }
        return;
    };
    let method = attr.attr.as_str();
    match (method, grouping_method(&attr.value)) {
        ("pivot_table", _) => check_pivot_table(checker, call),
        ("agg" | "apply", Some("resample")) => check_resampler(checker, call),
        ("agg" | "aggregate" | "transform", None | Some("groupby")) => {
            check_reducer(checker, call);
        }
        _ => {}
    }
    if matches!(method, "agg" | "aggregate") {
        check_whole_lambda(checker, call, method == "agg");
    }
}

/// `pivot_table(aggfunc=np.mean)`.
fn check_pivot_table<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    for name in ["aggfunc", "func"] {
        if let Some(keyword) = call.arguments.find_keyword(name) {
            check_callback(checker, &keyword.value, true);
        }
    }
}

/// `agg(f)`, `agg(func=f)`, `agg({"b": f})` and `agg(low=("b", f))`.
fn check_reducer<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    // Further arguments go to the function, and the named method can refuse them.
    let is_only_argument = call.arguments.len() == 1;
    for argument in &call.arguments.args {
        if let Expr::Dict(columns) = argument {
            for item in columns {
                check_callback(checker, &item.value, is_only_argument);
            }
        } else {
            check_callback(checker, argument, is_only_argument);
        }
    }
    for keyword in &call.arguments.keywords {
        match (keyword.arg.as_deref(), &keyword.value) {
            (Some(_), Expr::Tuple(pair)) => {
                if let Some(function) = pair.elts.get(1) {
                    check_callback(checker, function, true);
                }
            }
            (Some("func" | "aggfunc"), function) => {
                check_callback(checker, function, is_only_argument);
            }
            _ => {}
        }
    }
}

/// Report `lambda v: v.max()` or `np.max` in a place that also takes `"max"`.
fn check_callback<'a>(checker: &mut Checker<'a>, function: &'a Expr, can_fix: bool) {
    let (name, message) = if let Some(name) = reduction_in_lambda(function) {
        if !matches!(
            name,
            "min"
                | "max"
                | "median"
                | "count"
                | "nunique"
                | "sum"
                | "mean"
                | "std"
                | "var"
                | "prod"
        ) {
            return;
        }
        (
            name,
            format!(
                "Pass the name \"{name}\" in place of a lambda. A lambda runs in Python once per \
                 group."
            ),
        )
    } else if let Some(name) = numpy_member(checker, function)
        && matches!(name, "min" | "max" | "sum" | "mean" | "prod")
    {
        (
            name,
            format!(
                "Pass the name \"{name}\" in place of {}. A numpy function runs once per group.",
                checker.slice(function)
            ),
        )
    } else {
        return;
    };
    let fix = can_fix
        .then(|| replacement(checker, function.range(), format!("\"{name}\"")))
        .flatten();
    checker.report_full(&RULE, RULE.severity, function.range(), message, fix);
}

/// `resample("D").agg(f)` and `resample("D")["b"].apply(f)`.
fn check_resampler<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let ([function], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let source = checker.slice(call.func.as_ref());
    let (name, message) = if let Some(name) = reduction_in_lambda(function) {
        if !matches!(
            name,
            "sum"
                | "mean"
                | "min"
                | "max"
                | "median"
                | "count"
                | "std"
                | "var"
                | "first"
                | "last"
                | "nunique"
        ) {
            return;
        }
        (
            Some(name),
            format!(
                "This lambda runs in Python once per bin. Write {source}(\"{name}\"), which runs \
                 without Python per bin."
            ),
        )
    } else {
        match numpy_member(checker, function) {
            Some(name @ ("sum" | "mean" | "min" | "max")) => (
                Some(name),
                format!(
                    "A NumPy function passed to a resampler runs once per bin. Write \
                     {source}(\"{name}\")."
                ),
            ),
            // These differ from the named methods in degrees of freedom or missing values.
            Some("median" | "std" | "var") => (
                None,
                "A NumPy function passed to a resampler runs once per bin. Pass the name of the \
                 method, such as \"max\"."
                    .to_string(),
            ),
            _ => return,
        }
    };
    let fix = name.and_then(|name| replacement(checker, function.range(), format!("\"{name}\"")));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// `agg(lambda v: v.quantile(0.9))`, and `agg(lambda v: (v > 0).sum())`.
fn check_whole_lambda<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, counts_masks: bool) {
    let ([Expr::Lambda(lambda)], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let Some(value) = value_lambda(lambda) else {
        return;
    };
    if let Some((method @ ("quantile" | "std" | "var"), arguments)) = value.method_call()
        && any_over_expr(value.body, has_literal_argument)
    {
        let direct = format!(
            "{}.{method}{}",
            receiver_source(checker, call),
            checker.slice(arguments)
        );
        let message = format!("This lambda runs in Python once per group. Write {direct}.");
        let can_fix = groupby_takes(method, arguments) && !value.is_used_in_arguments(arguments);
        let rewrite = can_fix.then(|| Rewrite::from(direct));
        report_rewrite(checker, &RULE, call, message, rewrite);
    } else if counts_masks
        && let Some((Expr::Compare(mask), "sum" | "mean")) = method_without_arguments(value.body)
        && mask
            .operands
            .first()
            .is_some_and(|first| value.is_parameter(first))
    {
        checker.report(
            &RULE,
            call.range(),
            "This lambda runs in Python once per group. Build the mask on the whole column and sum \
             it by group, as in (df[\"b\"] > 0).groupby(df[\"k\"]).sum().",
        );
    }
}

fn value_lambda(lambda: &ExprLambda) -> Option<ValueLambda<'_>> {
    Some(ValueLambda {
        parameter: single_parameter(lambda)?,
        body: &lambda.body,
    })
}

/// The method in `lambda v: v.max()`.
fn reduction_in_lambda(function: &Expr) -> Option<&str> {
    let value = value_lambda(function.as_lambda_expr()?)?;
    let (reduced, method) = method_without_arguments(value.body)?;
    value.is_parameter(reduced).then_some(method)
}

/// `max` in `np.max`.
fn numpy_member<'a>(checker: &Checker<'a>, function: &'a Expr) -> Option<&'a str> {
    match qualified_in(checker, function, "numpy")?.segments() {
        [_, member] => Some(*member),
        _ => None,
    }
}

/// Returns `true` for a call with a number or a keyword among its arguments.
fn has_literal_argument(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    !call.arguments.keywords.is_empty()
        || call.arguments.args.iter().any(|argument| {
            matches!(
                argument,
                Expr::NumberLiteral(number)
                    if matches!(number.value, Number::Int(_) | Number::Float(_))
            )
        })
}

/// Returns `true` if the method of a groupby reads `arguments` like the method of a column.
///
/// The first argument of `Series.std` is `axis`, and that of the groupby method is `ddof`.
fn groupby_takes(method: &str, arguments: &Arguments) -> bool {
    let keywords: &[&str] = if method == "quantile" {
        &["q", "interpolation"]
    } else {
        &["ddof", "numeric_only"]
    };
    (method == "quantile" || arguments.args.is_empty())
        && !arguments.args.iter().any(Expr::is_starred_expr)
        && arguments.keywords.iter().all(|keyword| {
            keyword
                .arg
                .as_deref()
                .is_some_and(|name| keywords.contains(&name))
        })
}
