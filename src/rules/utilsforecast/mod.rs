pub mod future_exog_zero_horizon;
pub mod mase_without_train_df;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &future_exog_zero_horizon::RULE,
    &mase_without_train_df::RULE,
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
    let Some(name) = utilsforecast_callable(checker, &call.func) else {
        return;
    };
    match name {
        "future_exog_to_historic" => future_exog_zero_horizon::check(checker, call),
        "evaluate" => mase_without_train_df::check(checker, call),
        _ => {}
    }
}

pub(crate) fn utilsforecast_callable<'a>(checker: &Checker<'a>, func: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(func, "utilsforecast") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(func)?;
    match qualified.segments() {
        ["utilsforecast", .., name] => Some(name),
        _ => None,
    }
}
