pub mod decompose_custom_missing_functional;
pub mod diagnostics_on_training_rows;
pub mod invalid_functional_or_level;
pub mod unseeded_stochastic_diagnostics;
pub mod weights_keyword_argument;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &decompose_custom_missing_functional::RULE,
    &diagnostics_on_training_rows::RULE,
    &invalid_functional_or_level::RULE,
    &unseeded_stochastic_diagnostics::RULE,
    &weights_keyword_argument::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(name) = imported_name(checker, &call.func) else {
        return;
    };
    match name {
        "decompose" => {
            decompose_custom_missing_functional::check(checker, call);
            diagnostics_on_training_rows::check(checker, call, name);
            invalid_functional_or_level::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        "plot_murphy_diagram" | "compute_bias" | "plot_bias" | "plot_reliability_diagram" => {
            diagnostics_on_training_rows::check(checker, call, name);
            invalid_functional_or_level::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        "ElementaryScore"
        | "identification_function"
        | "PinballLoss"
        | "HomogeneousQuantileScore"
        | "HomogeneousExpectileScore" => {
            invalid_functional_or_level::check(checker, call, name);
        }
        "compute_marginal"
        | "plot_marginal"
        | "compute_permutation_importance"
        | "plot_permutation_importance" => {
            diagnostics_on_training_rows::check(checker, call, name);
            unseeded_stochastic_diagnostics::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        "compute_partial_dependence" => {
            unseeded_stochastic_diagnostics::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn imported_name<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    expr: &'a Expr,
) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "model_diagnostics") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["model_diagnostics", .., name] => Some(name),
        _ => None,
    }
}

pub(crate) fn positional_arg(args: &Arguments, index: usize) -> Option<&Expr> {
    if args.args.iter().take(index + 1).any(Expr::is_starred_expr) {
        return None;
    }
    args.args.get(index)
}

pub(crate) fn has_keyword_unpacking(args: &Arguments) -> bool {
    args.keywords.iter().any(|kw| kw.arg.is_none())
}

pub(crate) fn append_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    keyword: &str,
) -> Option<Edit> {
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
        TokenKind::Lpar => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{separator}{keyword}"), last.end()))
}

pub(crate) fn set_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    match arguments.find_keyword(name) {
        Some(keyword) => Some(Edit::range_replacement(
            value.to_string(),
            keyword.value.range(),
        )),
        None => append_keyword(checker, arguments, &format!("{name}={value}")),
    }
}
