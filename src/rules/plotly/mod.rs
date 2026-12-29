mod axis_title_column_name;
mod box_plot_ink;
mod default_template;
mod gauge_indicator;
mod marker_size_diameter;
mod mercator_choropleth;
mod pandas_backend;
mod pattern_fill;
mod polar_bar_area;
mod redundant_color;
mod sunburst_as_pie;
mod table_for_small_data;
mod three_d_for_two_d;

use ruff_diagnostics::Edit;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

#[cfg(feature = "typed")]
pub(crate) use default_template::TemplateState;

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::check(checker, call);
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::check_attribute(checker, attr);
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::check_stmt(checker, stmt);
    }
}

#[cfg(feature = "typed")]
pub(super) fn finish(checker: &mut Checker<'_>) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::finish(checker);
    }
}

pub const TYPED_RULES: &[&RuleMeta] = &[&default_template::RULE];

pub const RULES: &[&RuleMeta] = &[
    &axis_title_column_name::RULE,
    &box_plot_ink::RULE,
    &gauge_indicator::RULE,
    &marker_size_diameter::RULE,
    &mercator_choropleth::RULE,
    &pattern_fill::RULE,
    &polar_bar_area::RULE,
    &redundant_color::RULE,
    &sunburst_as_pie::RULE,
    &table_for_small_data::RULE,
    &three_d_for_two_d::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

/// A rule that reads one call of a plotly function or class.
type CallCheck = for<'a> fn(&mut Checker<'a>, &'a ExprCall, PlotlyCall<'a>);

const CALL_CHECKS: &[(&RuleMeta, CallCheck)] = &[
    (&axis_title_column_name::RULE, axis_title_column_name::check),
    (&box_plot_ink::RULE, box_plot_ink::check),
    (&gauge_indicator::RULE, gauge_indicator::check),
    (&marker_size_diameter::RULE, marker_size_diameter::check),
    (&mercator_choropleth::RULE, mercator_choropleth::check),
    (&pattern_fill::RULE, pattern_fill::check),
    (&polar_bar_area::RULE, polar_bar_area::check),
    (&redundant_color::RULE, redundant_color::check),
    (&sunburst_as_pie::RULE, sunburst_as_pie::check),
    (&table_for_small_data::RULE, table_for_small_data::check),
    (&three_d_for_two_d::RULE, three_d_for_two_d::check),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(callee) = &*call.func else {
        return;
    };
    if callee.attr.as_str() == "update_traces"
        && checker.is_rule_enabled(&marker_size_diameter::RULE)
    {
        marker_size_diameter::check_update(checker, call);
    }
    let Some(target) = plotly_call(checker, callee, &call.arguments) else {
        return;
    };
    for &(rule, check) in CALL_CHECKS {
        if checker.is_rule_enabled(rule) {
            check(checker, call, target);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// A function or class that a call reads from a plotly module.
#[derive(Clone, Copy)]
pub enum PlotlyCall<'a> {
    /// `px.<name>(...)`, or `df.plot.<name>(...)` in a file where pandas draws with plotly.
    Express(&'a str),
    /// `go.<name>(...)`.
    GraphObjects(&'a str),
}

fn plotly_call<'e>(
    checker: &Checker<'_>,
    callee: &'e ExprAttribute,
    arguments: &Arguments,
) -> Option<PlotlyCall<'e>> {
    let name = callee.attr.as_str();
    if let Some(module) = plotly_path(checker, &callee.value) {
        return match module.segments() {
            ["plotly", "express"] => Some(PlotlyCall::Express(name)),
            ["plotly", "graph_objects" | "graph_objs"] => Some(PlotlyCall::GraphObjects(name)),
            _ => None,
        };
    }
    // `df.plot.bar("a", "b")` passes x and y where `px.bar` takes the data frame.
    let is_plot = matches!(&*callee.value, Expr::Attribute(plot) if plot.attr.as_str() == "plot");
    (is_plot && arguments.args.is_empty() && pandas_backend::is_plotly(checker))
        .then_some(PlotlyCall::Express(name))
}

/// Resolve `expr` to its dotted path if its first name can only come from a `plotly` import.
fn plotly_path<'a: 'e, 'e>(checker: &Checker<'a>, expr: &'e Expr) -> Option<QualifiedName<'e>> {
    checker
        .semantic()
        .resolve_qualified_name(expr)
        .filter(|path| {
            path.segments().first() == Some(&"plotly")
                && checker.resolves_unambiguously_to_module(expr, "plotly")
        })
}

fn has_unpacked_keywords(arguments: &Arguments) -> bool {
    arguments
        .keywords
        .iter()
        .any(|keyword| keyword.arg.is_none())
}

/// Add `keywords`, written as `name=value`, after the last argument of a call.
fn append_keywords(checker: &Checker<'_>, arguments: &Arguments, keywords: &str) -> Option<Edit> {
    // A generator without its own parentheses must be the only argument.
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(arguments.range())
        .iter()
        .rev()
        .skip(1)
        .find(|token| !token.kind().is_trivia() && token.kind() != TokenKind::Comma)?;
    let separator = if arguments.is_empty() { "" } else { ", " };
    Some(Edit::insertion(
        format!("{separator}{keywords}"),
        last.end(),
    ))
}

/// Replace the last name of a dotted callee, such as `sunburst` in `px.sunburst`.
fn rename_callee(call: &ExprCall, name: &str) -> Option<Edit> {
    let callee = call.func.as_attribute_expr()?;
    Some(Edit::range_replacement(
        name.to_owned(),
        callee.attr.range(),
    ))
}

/// The value of `key` in `dict(key=value)` or `{"key": value}`.
fn mapping_value<'e>(checker: &Checker<'_>, mapping: &'e Expr, key: &str) -> Option<&'e Expr> {
    match mapping {
        Expr::Call(call) if checker.semantic().match_builtin_expr(&call.func, "dict") => call
            .arguments
            .find_keyword(key)
            .map(|keyword| &keyword.value),
        Expr::Dict(dict) => dict
            .items
            .iter()
            .find(|item| {
                item.key
                    .as_ref()
                    .is_some_and(|written| is_string(written, key))
            })
            .map(|item| &item.value),
        _ => None,
    }
}

fn is_string(expr: &Expr, text: &str) -> bool {
    matches!(expr, Expr::StringLiteral(literal) if literal.value.to_str() == text)
}

/// The last name of a callee, such as `sqrt` in `np.sqrt`.
fn last_name(callee: &Expr) -> Option<&str> {
    match callee {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

fn same(left: &Expr, right: &Expr) -> bool {
    ComparableExpr::from(left) == ComparableExpr::from(right)
}

fn is_number(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if !number.value.is_complex())
}
