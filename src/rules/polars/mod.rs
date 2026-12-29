pub mod polars_categorical_vs_enum;
pub mod polars_collect_in_loop;
pub mod polars_dataframe_orient;
pub mod polars_row_lag_on_time_series;
pub mod polars_silent_dtype_coercion;
pub mod polars_sql_frame_globals;
pub mod polars_when_without_otherwise;
pub mod removed_in_polars;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "putenv"
        && checker.is_rule_enabled(&removed_in_polars::RULE)
    {
        removed_in_polars::check_putenv(checker, call);
    }
    if checker.in_loop()
        && let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "collect"
        && checker.is_rule_enabled(&polars_collect_in_loop::RULE)
    {
        polars_collect_in_loop::check(checker, call, &attr.value);
    }
}

pub const TYPED_RULES: &[&RuleMeta] = &[&polars_collect_in_loop::RULE, &removed_in_polars::RULE];

pub const RULES: &[&RuleMeta] = &[
    &polars_when_without_otherwise::RULE,
    &polars_sql_frame_globals::RULE,
    &polars_dataframe_orient::RULE,
    &polars_categorical_vs_enum::RULE,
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
    if checker.is_rule_enabled(&polars_sql_frame_globals::RULE)
        && is_polars(checker, &call.func, "sql")
    {
        polars_sql_frame_globals::check(checker, call);
    }
    if checker.is_rule_enabled(&polars_dataframe_orient::RULE)
        && is_polars(checker, &call.func, "DataFrame")
    {
        polars_dataframe_orient::check(checker, call);
    }
    if checker.is_rule_enabled(&polars_categorical_vs_enum::RULE)
        && is_polars(checker, &call.func, "Series")
    {
        polars_categorical_vs_enum::check(checker, call);
    }
    if let Expr::Attribute(attr) = call.func.as_ref() {
        let name = attr.attr.as_str();
        if name == "then" && checker.is_rule_enabled(&polars_when_without_otherwise::RULE) {
            polars_when_without_otherwise::check(checker, call, &attr.value);
        }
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

fn is_polars(checker: &Checker<'_>, expr: &Expr, member: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(expr, &["polars", member])
        && checker.resolves_unambiguously_to_module(expr, "polars")
}
