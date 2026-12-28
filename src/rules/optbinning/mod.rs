mod binning_before_split;
mod continuous_binning_woe_metric;
mod invalid_bin_size;
mod invalid_monotonic_trend;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &binning_before_split::RULE,
    &continuous_binning_woe_metric::RULE,
    &invalid_bin_size::RULE,
    &invalid_monotonic_trend::RULE,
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
