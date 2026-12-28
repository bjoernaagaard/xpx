pub mod polars_row_lag_on_time_series;
pub mod polars_silent_dtype_coercion;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &polars_row_lag_on_time_series::RULE,
    &polars_silent_dtype_coercion::RULE,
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
        let name = attr.attr.as_str();
        if name == "cast" {
            polars_silent_dtype_coercion::check(checker, call);
        } else if polars_row_lag_on_time_series::is_lag_method(name)
            || polars_row_lag_on_time_series::is_rolling_method(name)
        {
            polars_row_lag_on_time_series::check(checker, call);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}
