pub mod deprecated_integration_classes;
pub mod lightgbm_tuner_cv_regression_stratified;
pub mod lightgbm_tuner_deprecated_feature_args;
pub mod lightgbm_tuner_missing_valid_sets;
pub mod optuna_search_cv_deprecated_distributions;
pub mod optuna_search_cv_missing_groups;
pub mod optuna_search_cv_nonpositive_max_iter;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &deprecated_integration_classes::RULE,
    &lightgbm_tuner_cv_regression_stratified::RULE,
    &lightgbm_tuner_deprecated_feature_args::RULE,
    &lightgbm_tuner_missing_valid_sets::RULE,
    &optuna_search_cv_deprecated_distributions::RULE,
    &optuna_search_cv_missing_groups::RULE,
    &optuna_search_cv_nonpositive_max_iter::RULE,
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
    if let Some(member) = integration_member(checker, &call.func) {
        deprecated_integration_classes::check(checker, call, member);
        match member {
            "LightGBMTuner" => {
                lightgbm_tuner_deprecated_feature_args::check(checker, call);
                lightgbm_tuner_missing_valid_sets::check(checker, call);
            }
            "LightGBMTunerCV" => {
                lightgbm_tuner_cv_regression_stratified::check(checker, call);
                lightgbm_tuner_deprecated_feature_args::check(checker, call);
            }
            "OptunaSearchCV" => {
                optuna_search_cv_nonpositive_max_iter::check(checker, call);
            }
            _ => {}
        }
        return;
    }

    if let Some(dist_name) = optuna_distribution_member(checker, &call.func) {
        optuna_search_cv_deprecated_distributions::check(checker, call, dist_name);
        return;
    }

    if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "fit"
    {
        optuna_search_cv_missing_groups::check(checker, call, &attr.value);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn integration_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if checker.resolves_unambiguously_to_module(expr, "optuna_integration") {
        let qname = checker.semantic().resolve_qualified_name(expr)?;
        return match qname.segments() {
            ["optuna_integration", .., member] => Some(member),
            _ => None,
        };
    }
    if checker.resolves_unambiguously_to_module(expr, "optuna") {
        let qname = checker.semantic().resolve_qualified_name(expr)?;
        return match qname.segments() {
            ["optuna", "integration", .., member] => Some(member),
            _ => None,
        };
    }
    None
}

pub(crate) fn optuna_distribution_member<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "optuna") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    match qname.segments() {
        ["optuna", .., member] => Some(member),
        _ => None,
    }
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
        _ if arguments.is_empty() => "",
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
