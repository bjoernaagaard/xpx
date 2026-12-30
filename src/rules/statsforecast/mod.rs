mod fitted_values_without_fitted;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&fitted_values_without_fitted::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&fitted_values_without_fitted::RULE)
        && call.arguments.is_empty()
        && let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "forecast_fitted_values"
    {
        fitted_values_without_fitted::check(checker, call, &attr.value);
    }
}
