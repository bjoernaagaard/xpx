mod binning_before_split;
mod continuous_binning_woe_metric;
mod invalid_bin_size;
mod invalid_monotonic_trend;
mod scorecard_scaling_config;
mod user_splits_fixed_without_user_splits;

use ruff_diagnostics::Edit;
use ruff_python_ast::{
    Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt, token::TokenKind,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &binning_before_split::RULE,
    &continuous_binning_woe_metric::RULE,
    &invalid_bin_size::RULE,
    &invalid_monotonic_trend::RULE,
    &scorecard_scaling_config::RULE,
    &user_splits_fixed_without_user_splits::RULE,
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
    let fname = function_name(&call.func);
    if matches!(fname, Some("fit" | "fit_transform"))
        && checker.is_rule_enabled(&binning_before_split::RULE)
    {
        binning_before_split::check(checker, call);
    }
    if matches!(fname, Some("transform" | "fit_transform"))
        && checker.is_rule_enabled(&continuous_binning_woe_metric::RULE)
    {
        continuous_binning_woe_metric::check(checker, call);
    }
    let Some(name) = optbinning_member(checker, &call.func) else {
        return;
    };
    if invalid_bin_size::accepts(name) && checker.is_rule_enabled(&invalid_bin_size::RULE) {
        invalid_bin_size::check(checker, call);
    }
    if invalid_monotonic_trend::accepts(name)
        && checker.is_rule_enabled(&invalid_monotonic_trend::RULE)
    {
        invalid_monotonic_trend::check(checker, call);
    }
    if name == "Scorecard" && checker.is_rule_enabled(&scorecard_scaling_config::RULE) {
        scorecard_scaling_config::check(checker, call);
    }
    if user_splits_fixed_without_user_splits::accepts(name)
        && checker.is_rule_enabled(&user_splits_fixed_without_user_splits::RULE)
    {
        user_splits_fixed_without_user_splits::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn optbinning_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "optbinning") {
        return None;
    }
    checker
        .semantic()
        .resolve_qualified_name(expr)?
        .segments()
        .last()
        .copied()
}

fn function_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

fn is_binner_ctor<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    matches!(
        optbinning_member(checker, &call.func),
        Some(
            "OptimalBinning"
                | "ContinuousOptimalBinning"
                | "MulticlassOptimalBinning"
                | "OptimalPWBinning"
                | "ContinuousOptimalPWBinning"
                | "BinningProcess"
                | "MDLP"
                | "SBOptimalBinning"
                | "OptimalBinning2D"
                | "ContinuousOptimalBinning2D"
        )
    )
}

fn has_trivia(checker: &Checker<'_>, args: &Arguments) -> bool {
    checker.indexer().comment_ranges().intersects(args.range())
        || checker
            .indexer()
            .continuation_line_starts()
            .iter()
            .any(|&start| {
                start < args.end()
                    && checker.locator().line_index(start)
                        >= checker.locator().line_index(args.start())
            })
}

fn append_keyword_edit(checker: &Checker<'_>, args: &Arguments, keyword: &str) -> Option<Edit> {
    if args.args.iter().any(Expr::is_generator_expr) {
        return None;
    }
    let mut tokens = checker
        .tokens()
        .in_range(args.range())
        .iter()
        .rev()
        .skip(1)
        .filter(|t| !t.kind().is_trivia());
    let last = tokens.find(|t| t.kind() != TokenKind::Comma)?;
    let prefix = if args.is_empty() { "" } else { ", " };
    Some(Edit::insertion(format!("{prefix}{keyword}"), last.end()))
}
