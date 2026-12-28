pub mod global_target_without_inverse;
mod intervals_without_calibration;
pub mod target_robust_invalid_scale;
pub mod weight_col_on_pipeline;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &global_target_without_inverse::RULE,
    &intervals_without_calibration::RULE,
    &target_robust_invalid_scale::RULE,
    &weight_col_on_pipeline::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(name) = mlforecast_callable(checker, &call.func) {
        match name {
            "GlobalSklearnTransformer" => global_target_without_inverse::check(checker, call),
            "LocalRobustScaler" => target_robust_invalid_scale::check(checker, call),
            _ => {}
        }
        return;
    }

    if checker.is_rule_enabled(&intervals_without_calibration::RULE)
        && let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "predict"
    {
        intervals_without_calibration::check(checker, call, &attr.value);
    }

    if let Expr::Attribute(attr) = call.func.as_ref()
        && matches!(attr.attr.as_str(), "fit" | "cross_validation")
    {
        weight_col_on_pipeline::check(checker, call, &attr.value);
    }
}

pub(crate) fn mlforecast_callable<'a>(checker: &Checker<'a>, func: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(func, "mlforecast") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(func)?;
    match qualified.segments() {
        ["mlforecast", .., name] => Some(name),
        _ => None,
    }
}
