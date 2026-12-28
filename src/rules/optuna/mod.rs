pub mod deprecated_suggest_api;
pub mod direction_and_directions;
pub mod log_distribution_nonpositive_low;
pub mod log_with_step;
pub mod unseeded_sampler;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &direction_and_directions::RULE,
    &deprecated_suggest_api::RULE,
    &log_distribution_nonpositive_low::RULE,
    &log_with_step::RULE,
    &unseeded_sampler::RULE,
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
    if let Expr::Attribute(attr) = call.func.as_ref() {
        match attr.attr.as_str() {
            "suggest_uniform" | "suggest_loguniform" | "suggest_discrete_uniform" => {
                deprecated_suggest_api::check(checker, call, attr);
            }
            "suggest_float" | "suggest_int" => {
                log_distribution_nonpositive_low::check(checker, call, attr);
                log_with_step::check(checker, call, attr);
            }
            _ => {}
        }
    }

    let Some(member) = optuna_member(checker, &call.func) else {
        return;
    };
    if member == "create_study" && checker.is_rule_enabled(&direction_and_directions::RULE) {
        direction_and_directions::check(checker, call);
    } else if matches!(
        member,
        "TPESampler"
            | "RandomSampler"
            | "CmaEsSampler"
            | "GPSampler"
            | "QMCSampler"
            | "NSGAIISampler"
            | "NSGAIIISampler"
    ) {
        unseeded_sampler::check(checker, call, member);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn optuna_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "optuna") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"optuna"))
        .then(|| segments.last().copied())
        .flatten()
}

pub(crate) fn append_keyword_edit(
    checker: &Checker<'_>,
    args: &Arguments,
    keyword: &str,
) -> Option<Edit> {
    if args.args.iter().any(Expr::is_generator_expr)
        || checker.indexer().comment_ranges().intersects(args.range())
    {
        return None;
    }
    let tokens = checker.tokens().in_range(args.range());
    let rpar = tokens.last()?;
    if rpar.kind() != TokenKind::Rpar {
        return None;
    }
    if args.is_empty() {
        return Some(Edit::insertion(keyword.to_string(), rpar.start()));
    }
    let last_non_trivia = tokens[..tokens.len().saturating_sub(1)]
        .iter()
        .rev()
        .find(|t| !t.kind().is_trivia() && t.kind() != TokenKind::Comma)?;
    Some(Edit::insertion(
        format!(", {keyword}"),
        last_non_trivia.end(),
    ))
}
