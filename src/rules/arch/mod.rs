pub mod analytic_forecast_horizon;
pub mod arch_ignored_argument;
pub mod arch_rejected_number;
pub mod arch_unknown_option;
pub mod arch_unseeded_draws;
pub mod fit_output_in_loop;
pub mod forecast_per_origin;
pub mod opt_bandwidth_as_bandwidth;
pub mod reindex_is_default;
pub mod removed_in_arch;
pub mod rescaled_units;
pub mod results_before_compute;
pub mod unscaled_returns;

use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Number, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &analytic_forecast_horizon::RULE,
    &arch_ignored_argument::RULE,
    &arch_rejected_number::RULE,
    &arch_unknown_option::RULE,
    &arch_unseeded_draws::RULE,
    &fit_output_in_loop::RULE,
    &forecast_per_origin::RULE,
    &opt_bandwidth_as_bandwidth::RULE,
    &reindex_is_default::RULE,
    &removed_in_arch::RULE,
    &rescaled_units::RULE,
    &results_before_compute::RULE,
    &unscaled_returns::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "arch/reindex-is-default",
        FixSafety::Unsafe,
        "`reindex=False` became the default in arch 6.2; dropping it changes forecast row counts on arch <= 6.1.0.",
    ),
    (
        "arch/removed-in-arch",
        FixSafety::Mixed,
        "The `arch.utility.cov` import move, comment-free `.state` rewrites, and `.generator` reads are safe. Adding or renaming `seed=`, renaming `plot_type=`, removing the future import, rewriting state calls with comments, and `.generator` writes are unsafe.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    removed_in_arch::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    removed_in_arch::check(checker, expr);
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    results_before_compute::check(checker, attr);
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(callee) = callee(checker, call) else {
        return;
    };
    arch_rejected_number::check(checker, call, callee);
    arch_unknown_option::check(checker, call, callee);
    arch_ignored_argument::check(checker, call, callee);
    arch_unseeded_draws::check(checker, call, callee);
    match callee {
        Callee::Arch(name) => {
            opt_bandwidth_as_bandwidth::check(checker, call, name);
            rescaled_units::check(checker, call, name);
            unscaled_returns::check(checker, call, name);
        }
        Callee::Method { name, receiver } => match name {
            "fit" => fit_output_in_loop::check(checker, call, receiver),
            "forecast" => {
                analytic_forecast_horizon::check_forecast(checker, call, receiver);
                forecast_per_origin::check(checker, call, receiver);
                reindex_is_default::check(checker, call, receiver);
            }
            "hedgehog_plot" => {
                analytic_forecast_horizon::check_hedgehog_plot(checker, call, receiver);
            }
            _ => {}
        },
    }
}

const MODEL_CONSTRUCTORS: &[&str] = &[
    "arch_model",
    "ARCHInMean",
    "ARX",
    "ConstantMean",
    "HARX",
    "LS",
    "MAMean",
    "ZeroMean",
];

const BOOTSTRAPS: &[&str] = &[
    "IIDBootstrap",
    "IndependentSamplesBootstrap",
    "StationaryBootstrap",
    "CircularBlockBootstrap",
    "MovingBlockBootstrap",
    "LocalBlockBootstrap",
];

const BLOCK_BOOTSTRAPS: &[&str] = &[
    "StationaryBootstrap",
    "CircularBlockBootstrap",
    "MovingBlockBootstrap",
    "LocalBlockBootstrap",
];

/// The multiple comparison tests of `arch.bootstrap`.
const COMPARISONS: &[&str] = &["SPA", "StepM", "MCS", "RealityCheck"];

const DISTRIBUTIONS: &[&str] = &["Normal", "StudentsT", "SkewStudent", "GeneralizedError"];

/// What a call calls: something imported from `arch`, or a method of an object of any type.
#[derive(Clone, Copy)]
pub enum Callee<'a> {
    Arch(&'a str),
    Method { name: &'a str, receiver: &'a Expr },
}

pub(crate) fn callee<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Callee<'a>> {
    if let Some(name) = arch_callable(checker, &call.func) {
        return Some(Callee::Arch(name));
    }
    let Expr::Attribute(func) = call.func.as_ref() else {
        return None;
    };
    Some(Callee::Method {
        name: func.attr.as_str(),
        receiver: &func.value,
    })
}

/// The unqualified name of a class or function that is imported from `arch`.
fn arch_callable<'a>(checker: &Checker<'a>, func: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(func, "arch") {
        return None;
    }
    let qualified_name = checker.semantic().resolve_qualified_name(func)?;
    match qualified_name.segments() {
        ["arch", .., name] => Some(name),
        _ => None,
    }
}

/// Returns `true` if `expr` is a call that satisfies `pred`, or a variable that the file assigns
/// from such calls (directly or through simple aliases) and binds in no other way.
pub(crate) fn traces_to_call<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    pred: &dyn Fn(&'a ExprCall) -> bool,
) -> bool {
    traces_to_call_depth(checker, expr, pred, 0)
}

fn traces_to_call_depth<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    pred: &dyn Fn(&'a ExprCall) -> bool,
    depth: u8,
) -> bool {
    if depth >= 4 {
        return false;
    }
    match expr {
        Expr::Call(call) => pred(call),
        Expr::Name(name) => {
            !checker.has_non_assign_binding_in_module(name.id.as_str())
                && checker.all_assignments_match(expr, |value| {
                    traces_to_call_depth(checker, value, pred, depth + 1)
                })
        }
        _ => false,
    }
}

/// Returns `true` if `expr` is an instance of one of the `arch` classes in `classes`.
pub(crate) fn is_instance_of<'a>(checker: &Checker<'a>, expr: &'a Expr, classes: &[&str]) -> bool {
    traces_to_call(checker, expr, &|call| {
        arch_callable(checker, &call.func).is_some_and(|name| classes.contains(&name))
    })
}

/// Returns `true` for a model that `arch_model` or a mean class builds.
pub(crate) fn is_arch_model<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_instance_of(checker, expr, MODEL_CONSTRUCTORS)
}

/// Returns `true` for the result of `fit` or `fix` on an `arch` model.
pub(crate) fn is_arch_result<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    traces_to_call(checker, expr, &|call| {
        fit_receiver(call).is_some_and(|model| is_arch_model(checker, model))
    })
}

pub(crate) fn is_arch_model_or_result<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_arch_model(checker, expr) || is_arch_result(checker, expr)
}

/// The model in `model.fit(...)` or `model.fix(...)`.
pub(crate) fn fit_receiver(call: &ExprCall) -> Option<&Expr> {
    match call.func.as_ref() {
        Expr::Attribute(func) if matches!(func.attr.as_str(), "fit" | "fix") => Some(&func.value),
        _ => None,
    }
}

/// Returns `true` for the result of an `arch_model` call that satisfies `pred`, when the file does
/// not give that model another `volatility`.
pub(crate) fn is_arch_model_result<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    pred: fn(&ExprCall) -> bool,
) -> bool {
    traces_to_call(checker, expr, &|fit| {
        fit_receiver(fit).is_some_and(|model| {
            traces_to_call(checker, model, &|call| {
                arch_callable(checker, &call.func) == Some("arch_model") && pred(call)
            }) && !has_replaced_volatility(checker, model)
        })
    })
}

fn has_replaced_volatility(checker: &Checker<'_>, model: &Expr) -> bool {
    let Expr::Name(model) = model else {
        return false;
    };
    any_over_body(checker.module_body(), |expr| {
        matches!(expr, Expr::Attribute(attr)
            if attr.ctx.is_store()
                && attr.attr.as_str() == "volatility"
                && matches!(attr.value.as_ref(), Expr::Name(name) if name.id == model.id))
    })
}

/// Returns `true` inside a `with` block that expects an error or a warning.
pub(crate) fn expected_to_raise(checker: &Checker<'_>) -> bool {
    let is_expectation = |expr: &Expr| {
        matches!(
            last_identifier(expr),
            Some(
                "raises"
                    | "warns"
                    | "assertRaises"
                    | "assertRaisesRegex"
                    | "assertWarns"
                    | "assertWarnsRegex"
            )
        )
    };
    checker.semantic().current_statements().any(|stmt| {
        matches!(stmt, Stmt::With(with)
            if with.items.iter().any(|item| any_over_expr(&item.context_expr, is_expectation)))
    })
}

/// `name` for the expressions `name` and `<object>.name`.
pub(crate) fn last_identifier(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

/// Returns `true` if a call passes `**mapping`, which can hold any argument.
pub(crate) fn has_keyword_unpacking(arguments: &Arguments) -> bool {
    arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

pub(crate) fn keyword_value<'a>(call: &'a ExprCall, name: &str) -> Option<&'a Expr> {
    call.arguments.find_keyword(name).map(|kw| &kw.value)
}

/// Returns `true` for a string literal that is one of `options` in any case, which is how arch
/// reads its options.
pub(crate) fn is_option(expr: &Expr, options: &[&str]) -> bool {
    matches!(expr, Expr::StringLiteral(string)
        if options.iter().any(|option| string.value.to_str().eq_ignore_ascii_case(option)))
}

/// The value of an integer literal, capped at `i64::MAX`.
pub(crate) fn int_value(expr: &Expr) -> Option<i64> {
    match expr {
        Expr::NumberLiteral(number) => match &number.value {
            Number::Int(value) => Some(value.as_i64().unwrap_or(i64::MAX)),
            _ => None,
        },
        _ => None,
    }
}

/// Returns `true` for a number literal other than 2, the power of a model of squared returns.
pub(crate) fn is_other_power(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(number) => match &number.value {
            Number::Int(value) => value.as_i64() != Some(2),
            Number::Float(value) => (value - 2.0).abs() > f64::EPSILON,
            Number::Complex { .. } => false,
        },
        _ => false,
    }
}

/// Add `keyword` (written as `name=value`) after the last argument of a call.
pub(crate) fn append_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    keyword: &str,
) -> Option<Edit> {
    // `f(x for x in y)` takes a second argument only after the generator gets parentheses.
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let range = arguments.range();
    let last = checker
        .tokens()
        .in_range(TextRange::new(range.start(), range.end()))
        .iter()
        .rev()
        .filter(|token| !token.kind().is_trivia())
        .nth(1)?;
    let separator = match last.kind() {
        _ if arguments.is_empty() => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{separator}{keyword}"), last.end()))
}

/// Set the keyword `name` of a call to the source text `value`.
pub(crate) fn set_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    match arguments.find_keyword(name) {
        Some(keyword) => {
            if checker
                .indexer()
                .comment_ranges()
                .intersects(keyword.value.range())
            {
                return None;
            }
            Some(Edit::range_replacement(
                value.to_string(),
                keyword.value.range(),
            ))
        }
        None => append_keyword(checker, arguments, &format!("{name}={value}")),
    }
}

/// The indentation of a statement that starts its own logical line, where a statement fits before it.
pub(crate) fn own_line_indentation<'a>(checker: &Checker<'a>, stmt: &Stmt) -> Option<&'a str> {
    let source = checker.source();
    if checker
        .indexer()
        .preceded_by_continuations(stmt.start(), source)
        .is_some()
    {
        return None;
    }
    indentation(source, stmt)
}
