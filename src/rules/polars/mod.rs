pub mod polars_assert_frame_equals;
pub mod polars_categorical_vs_enum;
pub mod polars_collect_in_loop;
pub mod polars_collect_then_lazy;
pub mod polars_collect_then_write;
pub mod polars_concat_in_loop;
pub mod polars_dataframe_orient;
pub mod polars_eager_read_before_query;
pub mod polars_groupby_join_over;
pub mod polars_join_asof_unsorted;
pub mod polars_join_without_validate;
pub mod polars_lazy_schema_property;
pub mod polars_pandas_api_name;
pub mod polars_pandas_round_trip;
pub mod polars_row_iteration;
pub mod polars_row_lag_on_time_series;
pub mod polars_silent_dtype_coercion;
pub mod polars_sort_then_head;
pub mod polars_sql_frame_globals;
pub mod polars_streaming_order;
pub mod polars_when_without_otherwise;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const TYPED_RULES: &[&RuleMeta] = &[
    &polars_collect_in_loop::RULE,
    &polars_assert_frame_equals::RULE,
    &polars_collect_then_lazy::RULE,
    &polars_collect_then_write::RULE,
    &polars_concat_in_loop::RULE,
    &polars_eager_read_before_query::RULE,
    &polars_groupby_join_over::RULE,
    &polars_join_asof_unsorted::RULE,
    &polars_join_without_validate::RULE,
    &polars_lazy_schema_property::RULE,
    &polars_pandas_api_name::RULE,
    &polars_pandas_round_trip::RULE,
    &polars_row_iteration::RULE,
    &polars_sort_then_head::RULE,
    &polars_streaming_order::RULE,
];

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.in_loop()
        && checker.is_rule_enabled(&polars_concat_in_loop::RULE)
        && is_polars(checker, &call.func, "concat")
    {
        polars_concat_in_loop::check(checker, call);
    }
    if checker.is_rule_enabled(&polars_pandas_round_trip::RULE)
        && is_polars(checker, &call.func, "from_pandas")
    {
        polars_pandas_round_trip::check(checker, call);
    }
    if call
        .func
        .as_name_expr()
        .is_some_and(|name| name.id == "sum")
        && checker.is_rule_enabled(&polars_row_iteration::RULE)
        && checker.semantic().has_builtin_binding("sum")
    {
        polars_row_iteration::check(checker, call);
    }
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    match attr.attr.as_str() {
        "equals" if checker.is_rule_enabled(&polars_assert_frame_equals::RULE) => {
            polars_assert_frame_equals::check(checker, call, &attr.value);
        }
        "collect" => {
            if checker.in_loop() && checker.is_rule_enabled(&polars_collect_in_loop::RULE) {
                polars_collect_in_loop::check(checker, call, &attr.value);
            }
            if checker.is_rule_enabled(&polars_streaming_order::RULE) {
                polars_streaming_order::check(checker, call, &attr.value);
            }
        }
        "lazy" => {
            if checker.is_rule_enabled(&polars_collect_then_lazy::RULE) {
                polars_collect_then_lazy::check(checker, call, &attr.value);
            }
            if checker.is_rule_enabled(&polars_eager_read_before_query::RULE) {
                polars_eager_read_before_query::check(checker, call, &attr.value);
            }
        }
        "write_csv" | "write_ndjson" | "write_parquet" | "write_ipc"
            if checker.is_rule_enabled(&polars_collect_then_write::RULE) =>
        {
            polars_collect_then_write::check(checker, call, attr);
        }
        "join" => {
            if checker.is_rule_enabled(&polars_groupby_join_over::RULE) {
                polars_groupby_join_over::check(checker, call, &attr.value);
            }
            if checker.is_rule_enabled(&polars_join_without_validate::RULE) {
                polars_join_without_validate::check(checker, call, &attr.value);
            }
        }
        "join_asof" if checker.is_rule_enabled(&polars_join_asof_unsorted::RULE) => {
            polars_join_asof_unsorted::check(checker, call, &attr.value);
        }
        "head" if checker.is_rule_enabled(&polars_sort_then_head::RULE) => {
            polars_sort_then_head::check(checker, call, &attr.value);
        }
        _ => {}
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    if !attr.ctx.is_load() {
        return;
    }
    match attr.attr.as_str() {
        "schema" | "columns" | "dtypes" | "width"
            if checker.is_rule_enabled(&polars_lazy_schema_property::RULE) =>
        {
            polars_lazy_schema_property::check(checker, attr);
        }
        _ if checker.is_rule_enabled(&polars_pandas_api_name::RULE) => {
            polars_pandas_api_name::check(checker, attr);
        }
        _ => {}
    }
}

#[cfg(feature = "typed")]
mod frames {
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall};
    use ruff_text_size::{Ranged, TextRange};

    use super::{Checker, RuleMeta};
    use crate::diagnostic::{Diagnostic, Evidence, Fact};
    use crate::edits::{expression_edit, in_debug_field};
    use crate::types::{ProbeId, TypeProvider};

    pub(super) fn method(expr: &Expr) -> Option<(&ExprAttribute, &ExprCall)> {
        let call = expr.as_call_expr()?;
        Some((call.func.as_attribute_expr()?, call))
    }

    pub(super) fn has_option(args: &Arguments, names: &[&str]) -> bool {
        args.keywords.iter().any(|kw| {
            kw.arg
                .as_ref()
                .is_none_or(|name| names.contains(&name.as_str()))
        })
    }

    pub(super) fn frame_evidence(
        checker: &Checker<'_>,
        receiver: &Expr,
        probe: ProbeId,
    ) -> Option<Evidence> {
        let evidence = checker.facts()?.provider().matches_probe(receiver, probe);
        evidence
            .matched
            .then(|| Evidence::new(receiver.range(), Fact::Type(evidence)))
    }

    pub(super) fn frame_diagnostic(
        checker: &Checker<'_>,
        rule: &'static RuleMeta,
        range: TextRange,
        message: impl Into<String>,
        receiver: &Expr,
        probe: ProbeId,
    ) -> Option<Diagnostic> {
        let evidence = frame_evidence(checker, receiver, probe)?;
        let mut diagnostic = checker.diagnostic(rule, range, message);
        diagnostic.evidence.push(evidence);
        Some(diagnostic)
    }

    pub(super) fn replace_call(
        checker: &Checker<'_>,
        call: &ExprCall,
        replacement: String,
    ) -> Option<Fix> {
        if in_debug_field(checker, call.range())
            || checker.indexer().comment_ranges().intersects(call.range())
        {
            return None;
        }
        Some(Fix::unsafe_edit(expression_edit(
            checker,
            call.range(),
            replacement,
        )))
    }
}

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
