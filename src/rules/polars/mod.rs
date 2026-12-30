pub mod polars_categorical_vs_enum;
pub mod polars_dataframe_orient;
pub mod polars_eager_read_before_query;
pub mod polars_list_to_struct_explicit_fields;
pub mod polars_non_scalar_expr_argument;
pub mod polars_row_lag_on_time_series;
pub mod polars_search_sorted_list_target;
pub mod polars_silent_dtype_coercion;
pub mod polars_sql_frame_globals;
pub mod polars_when_without_otherwise;
pub mod single_row_materialization;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &polars_when_without_otherwise::RULE,
    &polars_sql_frame_globals::RULE,
    &polars_dataframe_orient::RULE,
    &polars_categorical_vs_enum::RULE,
    &polars_row_lag_on_time_series::RULE,
    &polars_search_sorted_list_target::RULE,
    &polars_silent_dtype_coercion::RULE,
    &polars_eager_read_before_query::RULE,
    &single_row_materialization::RULE,
    &polars_non_scalar_expr_argument::RULE,
    &polars_list_to_struct_explicit_fields::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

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
        if matches!(name, "select" | "filter")
            && checker.is_rule_enabled(&polars_eager_read_before_query::RULE)
        {
            polars_eager_read_before_query::check(checker, attr, &call.arguments);
        }
        if matches!(name, "to_dicts" | "rows")
            && checker.is_rule_enabled(&single_row_materialization::RULE)
        {
            single_row_materialization::check(checker, call, &attr.value, name);
        }
        if name == "to_struct"
            && checker.is_rule_enabled(&polars_list_to_struct_explicit_fields::RULE)
        {
            polars_list_to_struct_explicit_fields::check(checker, attr, &call.arguments);
        }
        if name == "search_sorted"
            && checker.is_rule_enabled(&polars_search_sorted_list_target::RULE)
        {
            polars_search_sorted_list_target::check(checker, call, &attr.value);
        }
        if matches!(
            name,
            "head" | "tail" | "limit" | "top_k" | "bottom_k" | "slice"
        ) && checker.is_rule_enabled(&polars_non_scalar_expr_argument::RULE)
        {
            polars_non_scalar_expr_argument::check(checker, attr, &call.arguments);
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

fn is_polars(checker: &Checker<'_>, expr: &Expr, member: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(expr, &["polars", member])
        && checker.resolves_unambiguously_to_module(expr, "polars")
}
