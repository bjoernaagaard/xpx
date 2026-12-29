pub mod aggregate_then_merge_back;
pub mod apply_arithmetic;
pub mod apply_axis_1;
pub mod apply_cast;
pub mod apply_comparison;
pub mod apply_condition;
pub mod apply_date_expression;
pub mod apply_date_method;
pub mod apply_date_part;
pub mod apply_known_function;
pub mod apply_math_function;
pub mod apply_on_dates;
pub mod apply_parse_date;
pub mod apply_pd_series;
pub mod apply_recomputes_aggregate;
pub mod apply_text_method;
pub mod assign_drops_alignment;
pub mod assign_echo_keywords;
pub mod astype_then_to_numpy;
pub mod chained_assignment;
pub mod chunked_csv_concat;
pub mod column_loop;
pub mod column_loop_to_long;
pub mod compare_to_missing;
pub mod concat_columns_unchecked;
pub mod concat_in_loop;
pub mod concat_then_category;
pub mod convert_then_drop_zone;
pub mod copy_after_indexing;
pub mod copy_in_chain;
pub mod csv_round_trip;
pub mod date_part_key;
pub mod date_range_slice;
pub mod date_range_then_localize;
pub mod datetime_unit_check;
pub mod day_frequency_with_time_zone;
pub mod deprecated_in_pandas_3;
pub mod divide_by_shift;
pub mod empty_guard;
pub mod enumerate_map_encoding;
pub mod epoch_from_int_cast;
pub mod filter_before_frame;
pub mod filter_items;
pub mod frame_growth_in_loop;
pub mod frame_rebuilt_from_columns;
pub mod groupby_apply;
pub mod groupby_apply_reads_key;
pub mod groupby_filter_lambda;
pub mod groupby_first_skips_missing;
pub mod groupby_lambda;
pub mod groupby_lambda_arithmetic;
pub mod groupby_lambda_window;
pub mod groupby_loop_collects;
pub mod groupby_then_reset_index;
pub mod in_column;
pub mod index_loop;
pub mod index_plus_offset;
pub mod index_time_mask;
pub mod index_year_mask;
pub mod inline_column_list;
pub mod inplace_on_column;
pub mod inplace_result_assigned;
pub mod integer_lag_on_datetime_index;
pub mod lambda_in_assign;
pub mod len_of_filter;
pub mod level_values_unique;
pub mod list_over_column;
pub mod literal_contains;
pub mod lookup_per_row;
pub mod mask_precedence;
pub mod matplotlib_on_frame;
pub mod melt_default_names;
pub mod merge_asof_unsorted;
pub mod merge_indicator_anti_join;
pub mod merge_on_both_indexes;
pub mod merge_without_on;
pub mod mixed_offsets_without_utc;
pub mod multiindex_from_tuples;
pub mod named_agg_lambda;
pub mod nested_np_where;
pub mod numpy_round_trip;
pub mod object_dates;
pub mod object_dtype_check;
pub mod pickle_or_hdf_storage;
pub mod pivot_table_default_mean;
pub mod plot_kind_argument;
pub mod positional_key_on_labels;
pub mod query_string;
pub mod range_mask;
pub mod read_csv_converters;
pub mod read_csv_slow_option;
pub mod read_json_lines_engine;
pub mod read_parquet_all_columns;
pub mod read_parquet_then_filter;
pub mod read_then_head;
pub mod reassign_ladder;
pub mod reduction_level_argument;
pub mod reindex_to_date_range;
pub mod rename_after_agg;
pub mod repeat_rows_by_index;
pub mod repeated_reset_index;
pub mod replace_with_mapping;
pub mod rolling_apply;
pub mod row_loop;
pub mod row_window_on_uneven_times;
pub mod set_index_then_resample;
pub mod silent_dtype_coercion;
pub mod sort_then_head;
pub mod stack_dropna;
pub mod stack_then_reset_index;
pub mod step_joins_existing_column;
pub mod step_order;
pub mod step_reads_later_column;
pub mod str_replace_regex_default;
pub mod strftime_date_part;
pub mod strftime_round_trip;
pub mod subtract_shift;
pub mod text_time_key;
pub mod timedelta_per_value;
pub mod to_csv_append_header;
pub mod to_csv_index;
pub mod to_datetime_then_localize;
pub mod tuple_slice_on_levels;
pub mod tz_localize_without_dst;
pub mod unstack_without_fill;
pub mod value_counts_share;
pub mod write_through_values;
pub mod zip_over_columns;

use std::path::{Component, Path};

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{any_over_body, any_over_expr, map_subscript};
use ruff_python_ast::identifier::Identifier;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::token::{TokenKind, parenthesized_range};
use ruff_python_ast::traversal::{self, EnclosingSuite};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    AnyNodeRef, ArgOrKeyword, Arguments, CmpOp, Comprehension, Expr, ExprAttribute, ExprCall,
    ExprLambda, ExprList, ExprSubscript, Int, ModModule, Number, Operator, Stmt, StmtFor,
    StmtFunctionDef, UnaryOp,
};
use ruff_python_semantic::analyze::typing;
use ruff_python_semantic::{Binding, BindingKind, NodeId, ResolvedReferenceId};
use ruff_python_trivia::{SimpleTokenKind, SimpleTokenizer};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::edits::{
    ImportEdit, ImportTarget, binds_or_suspends, comprehension_clause, is_target_read_after,
    iterable_source, range_in_parent, resolve_import,
};
use crate::registry::{FixSafety, RuleMeta};

pub mod builtin_on_column;
pub mod filter_ladder;
pub mod frame_append;
pub mod frame_column_write;
pub mod merge_without_validate;
pub mod nested_step_calls;
pub mod no_inplace;
pub mod plot_without_plotly_backend;
pub mod removed_in_pandas_3;
pub mod sort_then_reset_index;

pub const TYPED_RULES: &[&RuleMeta] = &[
    &builtin_on_column::RULE,
    &filter_ladder::RULE,
    &frame_append::RULE,
    &frame_column_write::RULE,
    &merge_without_validate::RULE,
    &nested_step_calls::RULE,
    &no_inplace::RULE,
    &plot_without_plotly_backend::RULE,
    &removed_in_pandas_3::RULE,
    &sort_then_reset_index::RULE,
];

#[cfg(feature = "typed")]
use crate::diagnostic::{Evidence, Fact};
#[cfg(feature = "typed")]
use crate::types::{TypeEvidence, TypeProvider, TypeUncertainty};

#[cfg(feature = "typed")]
fn typed_enabled(checker: &Checker<'_>, rule: &'static RuleMeta) -> bool {
    checker.is_rule_enabled(rule)
        && checker
            .facts()
            .is_some_and(|facts| !facts.pandas_shadowed())
}

#[cfg(feature = "typed")]
fn check_pandas_3_removals(checker: &Checker<'_>) -> bool {
    // An explicit upgrade can unlock a replacement before the removal.
    typed_enabled(checker, &removed_in_pandas_3::RULE)
        && (checker.config().targets.get("pandas").is_some()
            || checker.targets_since("pandas", &[3, 0]))
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let name = match call.func.as_ref() {
        Expr::Attribute(attr) => attr.attr.as_str(),
        Expr::Name(name) => name.id.as_str(),
        _ => "",
    };
    if (name == "merge" || call.func.is_name_expr())
        && typed_enabled(checker, &merge_without_validate::RULE)
    {
        let function = is_pandas_function(checker, &call.func, "merge");
        if function || (name == "merge" && call.func.is_attribute_expr()) {
            merge_without_validate::check(checker, call, function);
        }
    }
    match name {
        "append" if typed_enabled(checker, &frame_append::RULE) => {
            frame_append::check(checker, call);
        }
        "reset_index" if typed_enabled(checker, &sort_then_reset_index::RULE) => {
            sort_then_reset_index::check(checker, call);
        }
        _ => {}
    }
    if call.arguments.find_keyword("inplace").is_some() && typed_enabled(checker, &no_inplace::RULE)
    {
        no_inplace::check(checker, call);
    }
    if call.arguments.len() == 1 {
        if typed_enabled(checker, &builtin_on_column::RULE) {
            builtin_on_column::check(checker, call);
        }
        if call.func.is_name_expr() && typed_enabled(checker, &nested_step_calls::RULE) {
            nested_step_calls::check(checker, call);
        }
    }
    if typed_enabled(checker, &plot_without_plotly_backend::RULE) {
        plot_without_plotly_backend::check(checker, call);
    }
    if check_pandas_3_removals(checker) {
        removed_in_pandas_3::check(checker, call, name);
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if stmt.is_assign_stmt() {
        if typed_enabled(checker, &frame_column_write::RULE) {
            frame_column_write::check(checker, stmt);
        }
        if typed_enabled(checker, &filter_ladder::RULE) {
            filter_ladder::check(checker, stmt);
        }
    }
    if typed_enabled(checker, &plot_without_plotly_backend::RULE) {
        plot_without_plotly_backend::check_stmt(checker, stmt);
    }
    if check_pandas_3_removals(checker) {
        removed_in_pandas_3::check_stmt(checker, stmt);
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if let Expr::Attribute(attr) = expr
        && typed_enabled(checker, &plot_without_plotly_backend::RULE)
    {
        plot_without_plotly_backend::check_attribute(checker, attr);
    }
    if matches!(
        expr,
        Expr::Attribute(_) | Expr::Compare(_) | Expr::Subscript(_)
    ) && check_pandas_3_removals(checker)
    {
        removed_in_pandas_3::check_expr(checker, expr);
    }
}

#[cfg(feature = "typed")]
pub(super) fn finish_typed_module(checker: &mut Checker<'_>) {
    if typed_enabled(checker, &plot_without_plotly_backend::RULE) {
        plot_without_plotly_backend::finish(checker);
    }
}

/// A syntax-only variant may still report an unresolved receiver. Never use
/// that evidence for a positive type predicate or a safe fix.
#[cfg(feature = "typed")]
struct Receiver {
    evidence: Evidence,
}

#[cfg(feature = "typed")]
impl Receiver {
    fn infer(checker: &Checker<'_>, expr: &Expr) -> Option<Self> {
        let provider = checker.facts()?.provider();
        let (classes, uncertainty) = provider.nominal_fqns(expr);
        let matched = match (classes.as_slice(), uncertainty) {
            ([_, ..], TypeUncertainty::None)
                if classes.iter().all(|class| {
                    class.module.starts_with("pandas.") || class.module == "pandas"
                }) =>
            {
                true
            }
            ([], TypeUncertainty::Dynamic | TypeUncertainty::Unresolved) => {
                if checker
                    .semantic()
                    .resolve_qualified_name(expr)
                    .is_some_and(|name| name.segments().first() != Some(&"pandas"))
                {
                    return None;
                }
                false
            }
            _ => return None,
        };
        let display = provider.display_type(expr);
        let evidence = if matched {
            TypeEvidence::matched_with(classes, display, None)
        } else {
            TypeEvidence::unmatched(
                uncertainty,
                classes,
                display,
                Some("The call matches a pandas API, but the receiver type is unproven.".into()),
            )
        };
        Some(Self {
            evidence: Evidence::new(expr.range(), Fact::Type(evidence)),
        })
    }

    fn known(&self) -> bool {
        matches!(&self.evidence.fact, Fact::Type(ty) if ty.matched)
    }

    fn all_kinds(&self, matches: fn(&str) -> bool) -> bool {
        matches!(&self.evidence.fact, Fact::Type(ty) if ty.matched
            && ty.matched_fqns.iter().all(|class| matches(&class.name)))
    }

    fn frame(&self) -> bool {
        self.all_kinds(|kind| kind == "DataFrame")
    }

    fn frame_or_series(&self) -> bool {
        self.all_kinds(|kind| matches!(kind, "DataFrame" | "Series"))
    }

    fn series_or_index(&self) -> bool {
        self.all_kinds(|kind| kind == "Series" || kind.ends_with("Index"))
    }
}

#[cfg(feature = "typed")]
fn emit_typed(
    checker: &mut Checker<'_>,
    variant: impl Into<crate::upgrade::Variant>,
    range: TextRange,
    message: impl Into<String>,
    evidence: Evidence,
    fix: Option<Fix>,
) {
    let variant = variant.into();
    let mut diagnostic = checker.diagnostic(variant.rule, range, message);
    diagnostic.evidence.push(evidence);
    let semantic = checker.semantic();
    if !(crate::edits::in_debug_field(checker, range)
        || (semantic.in_annotation() && semantic.future_annotations_or_stub()))
    {
        diagnostic.fix = fix;
    }
    checker.emit_variant(diagnostic, variant);
}

#[cfg(feature = "typed")]
fn single_argument(call: &ExprCall) -> Option<&Expr> {
    let [arg] = call.arguments.args.as_ref() else {
        return None;
    };
    (call.arguments.keywords.is_empty() && !arg.is_starred_expr()).then_some(arg)
}

#[cfg(feature = "typed")]
fn literal(expr: &Expr) -> Option<&str> {
    Some(expr.as_string_literal_expr()?.value.to_str())
}

#[cfg(feature = "typed")]
fn is_true(expr: &Expr) -> bool {
    expr.as_boolean_literal_expr().is_some_and(|b| b.value)
}

/// The step and filter rules require a visible pandas constructor or an
/// annotated parameter, not just an inferred return type of a user function.
#[cfg(feature = "typed")]
fn direct_frame<'a>(checker: &Checker<'a>, frame: &'a Expr) -> bool {
    let Some(facts) = checker.facts() else {
        return false;
    };
    let value = if let Expr::Name(name) = frame {
        let Some(defs) = facts.local_definitions(name) else {
            return false;
        };
        let [def] = defs.as_slice() else {
            return false;
        };
        let Some(value) = facts.definition_value(*def) else {
            return matches!(
                def.kind(facts.provider().db()),
                ty_python_core::definition::DefinitionKind::Parameter(_)
            );
        };
        value
    } else {
        frame
    };
    value.as_call_expr().is_some_and(|call| {
        facts
            .provider()
            .library_member(&call.func, "pandas")
            .is_some_and(|name| {
                name.starts_with("read_")
                    || matches!(
                        name.as_str(),
                        "DataFrame" | "concat" | "merge" | "json_normalize"
                    )
            })
    })
}

/// Return the full run only at its first assignment. A cell marker breaks
/// adjacency even when the Python AST contains no intervening statement.
#[cfg(feature = "typed")]
fn assignment_run<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    matches: impl Fn(&'a Stmt) -> bool,
) -> Option<&'a [Stmt]> {
    let suite = enclosing_suite(checker, stmt, checker.semantic().current_statement_id()?)?;
    let adjacent = |a: &Stmt, b: &Stmt| {
        !reassign_ladder::has_cell_marker(checker, TextRange::new(a.end(), b.start()))
    };
    if suite
        .previous_sibling()
        .is_some_and(|prev| matches(prev) && adjacent(prev, stmt))
    {
        return None;
    }
    let mut previous = stmt;
    let following = suite.next_siblings();
    let count = following
        .iter()
        .take_while(|&next| {
            let keep = matches(next) && adjacent(previous, next);
            previous = next;
            keep
        })
        .count();
    Some(&following[..count])
}

pub const RULES: &[&RuleMeta] = &[
    &aggregate_then_merge_back::RULE,
    &apply_arithmetic::RULE,
    &apply_axis_1::RULE,
    &apply_cast::RULE,
    &apply_comparison::RULE,
    &apply_condition::RULE,
    &apply_date_expression::RULE,
    &apply_date_method::RULE,
    &apply_date_part::RULE,
    &apply_known_function::RULE,
    &apply_math_function::RULE,
    &apply_on_dates::RULE,
    &apply_parse_date::RULE,
    &apply_pd_series::RULE,
    &apply_recomputes_aggregate::RULE,
    &apply_text_method::RULE,
    &assign_drops_alignment::RULE,
    &assign_echo_keywords::RULE,
    &astype_then_to_numpy::RULE,
    &chained_assignment::RULE,
    &chunked_csv_concat::RULE,
    &column_loop::RULE,
    &column_loop_to_long::RULE,
    &compare_to_missing::RULE,
    &concat_columns_unchecked::RULE,
    &concat_in_loop::RULE,
    &concat_then_category::RULE,
    &convert_then_drop_zone::RULE,
    &copy_after_indexing::RULE,
    &copy_in_chain::RULE,
    &csv_round_trip::RULE,
    &date_part_key::RULE,
    &date_range_slice::RULE,
    &date_range_then_localize::RULE,
    &datetime_unit_check::RULE,
    &day_frequency_with_time_zone::RULE,
    &deprecated_in_pandas_3::RULE,
    &divide_by_shift::RULE,
    &empty_guard::RULE,
    &enumerate_map_encoding::RULE,
    &epoch_from_int_cast::RULE,
    &filter_before_frame::RULE,
    &filter_items::RULE,
    &frame_growth_in_loop::RULE,
    &frame_rebuilt_from_columns::RULE,
    &groupby_apply::RULE,
    &groupby_apply_reads_key::RULE,
    &groupby_filter_lambda::RULE,
    &groupby_first_skips_missing::RULE,
    &groupby_lambda::RULE,
    &groupby_lambda_arithmetic::RULE,
    &groupby_lambda_window::RULE,
    &groupby_loop_collects::RULE,
    &groupby_then_reset_index::RULE,
    &in_column::RULE,
    &index_loop::RULE,
    &index_plus_offset::RULE,
    &index_time_mask::RULE,
    &index_year_mask::RULE,
    &inline_column_list::RULE,
    &inplace_on_column::RULE,
    &inplace_result_assigned::RULE,
    &integer_lag_on_datetime_index::RULE,
    &lambda_in_assign::RULE,
    &len_of_filter::RULE,
    &level_values_unique::RULE,
    &list_over_column::RULE,
    &literal_contains::RULE,
    &lookup_per_row::RULE,
    &mask_precedence::RULE,
    &matplotlib_on_frame::RULE,
    &melt_default_names::RULE,
    &merge_asof_unsorted::RULE,
    &merge_indicator_anti_join::RULE,
    &merge_on_both_indexes::RULE,
    &merge_without_on::RULE,
    &mixed_offsets_without_utc::RULE,
    &multiindex_from_tuples::RULE,
    &named_agg_lambda::RULE,
    &nested_np_where::RULE,
    &numpy_round_trip::RULE,
    &object_dates::RULE,
    &object_dtype_check::RULE,
    &pickle_or_hdf_storage::RULE,
    &pivot_table_default_mean::RULE,
    &plot_kind_argument::RULE,
    &positional_key_on_labels::RULE,
    &query_string::RULE,
    &range_mask::RULE,
    &read_csv_converters::RULE,
    &read_csv_slow_option::RULE,
    &read_json_lines_engine::RULE,
    &read_parquet_all_columns::RULE,
    &read_parquet_then_filter::RULE,
    &read_then_head::RULE,
    &reassign_ladder::RULE,
    &reduction_level_argument::RULE,
    &reindex_to_date_range::RULE,
    &rename_after_agg::RULE,
    &repeat_rows_by_index::RULE,
    &repeated_reset_index::RULE,
    &replace_with_mapping::RULE,
    &rolling_apply::RULE,
    &row_loop::RULE,
    &row_window_on_uneven_times::RULE,
    &set_index_then_resample::RULE,
    &silent_dtype_coercion::RULE,
    &sort_then_head::RULE,
    &stack_dropna::RULE,
    &stack_then_reset_index::RULE,
    &step_joins_existing_column::RULE,
    &step_reads_later_column::RULE,
    &str_replace_regex_default::RULE,
    &strftime_date_part::RULE,
    &strftime_round_trip::RULE,
    &subtract_shift::RULE,
    &text_time_key::RULE,
    &timedelta_per_value::RULE,
    &to_csv_append_header::RULE,
    &to_csv_index::RULE,
    &to_datetime_then_localize::RULE,
    &tuple_slice_on_levels::RULE,
    &tz_localize_without_dst::RULE,
    &unstack_without_fill::RULE,
    &value_counts_share::RULE,
    &write_through_values::RULE,
    &zip_over_columns::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[
    (
        "pandas/column-loop",
        "the fix replaces the whole loop and is withheld when that drops a comment, and each \
         fixable sample loop has its `# xpd:` marker after the colon; tests/pandas.rs covers the \
         fix",
    ),
    (
        "pandas/filter-before-frame",
        "the fix writes two statements for an assignment, and the only sample is a `return` of \
         records without `columns=`; tests/pandas.rs covers the fix",
    ),
    (
        "pandas/groupby-loop-collects",
        "the fix replaces the whole loop and is withheld when that drops a comment, and the only \
         sample loop has its `# xpd:` marker after the colon; tests/pandas.rs covers the fix",
    ),
    (
        "pandas/repeat-rows-by-index",
        "the fix needs the statement after the repeat, which names the column of positions, and \
         the only sample returns the repeated rows; tests/pandas.rs covers the fix",
    ),
];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "pandas/lambda-in-assign",
        FixSafety::Unsafe,
        "`pd.col` came in pandas 3.0, so the fix raises AttributeError on an older version although \
         the spec calls it safe",
    ),
    (
        "pandas/plot-kind-argument",
        FixSafety::Mixed,
        "Only receivers proven to originate from pandas can safely rewrite `.plot(kind=...)` to \
         `.plot.<kind>(...)`; unverified receivers use an unsafe fix",
    ),
    (
        "pandas/read-parquet-all-columns",
        FixSafety::Mixed,
        "Scalar f-string column labels are evaluated twice after rewriting and can have side \
         effects in `__format__`, so scalar f-strings use an unsafe fix while literal strings and \
         column lists remain safe",
    ),
];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, _module: &'a ModModule) {
    step_order::check(checker);
}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    match stmt {
        Stmt::Assign(_) | Stmt::AugAssign(_) | Stmt::AnnAssign(_) | Stmt::Expr(_) => {
            chained_assignment::check(checker, stmt);
            concat_in_loop::check(checker, stmt);
            deprecated_in_pandas_3::check_option(checker, stmt);
            frame_growth_in_loop::check(checker, stmt);
            index_plus_offset::check(checker, stmt);
            write_through_values::check(checker, stmt);
            match stmt {
                Stmt::Assign(statement) => {
                    inplace_result_assigned::check(checker, statement);
                    read_parquet_then_filter::check(checker, stmt);
                    reassign_ladder::check(checker, stmt);
                }
                Stmt::Expr(statement) => inplace_on_column::check(checker, statement),
                _ => {}
            }
        }
        Stmt::For(statement) => {
            column_loop::check(checker, Loop::For(statement));
            column_loop_to_long::check(checker, Loop::For(statement));
            groupby_loop_collects::check(checker, statement);
            index_loop::check(checker, Loop::For(statement));
            list_over_column::check_loop(checker, statement);
            row_loop::check(checker, Loop::For(statement));
            zip_over_columns::check(checker, Loop::For(statement));
        }
        Stmt::FunctionDef(function) => {
            numpy_round_trip::check(checker, function);
            repeated_reset_index::check(checker, function);
        }
        _ => {}
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    match expr {
        Expr::Attribute(_) => assign_drops_alignment::check(checker, expr),
        Expr::Call(_) => {
            assign_drops_alignment::check(checker, expr);
            datetime_unit_check::check(checker, expr);
            day_frequency_with_time_zone::check(checker, expr);
        }
        Expr::BinOp(binary) => {
            day_frequency_with_time_zone::check(checker, expr);
            divide_by_shift::check(checker, binary);
            epoch_from_int_cast::check(checker, binary);
            range_mask::check(checker, binary);
            subtract_shift::check(checker, binary);
            value_counts_share::check(checker, binary);
        }
        Expr::Compare(compare) => {
            compare_to_missing::check(checker, compare);
            datetime_unit_check::check(checker, expr);
            in_column::check(checker, compare);
            mask_precedence::check(checker, compare);
            merge_indicator_anti_join::check(checker, compare);
            object_dtype_check::check_compare(checker, compare);
            strftime_round_trip::check_compare(checker, compare);
        }
        Expr::Subscript(subscript) => {
            date_range_slice::check(checker, subscript);
            index_time_mask::check(checker, subscript);
            index_year_mask::check(checker, subscript);
            inline_column_list::check_subscript(checker, subscript);
            lambda_in_assign::check_subscript(checker, subscript);
            positional_key_on_labels::check(checker, subscript);
            read_parquet_all_columns::check(checker, subscript);
            read_then_head::check_subscript(checker, subscript);
            repeat_rows_by_index::check(checker, subscript);
            sort_then_head::check_subscript(checker, subscript);
            tuple_slice_on_levels::check(checker, subscript);
        }
        Expr::If(conditional) => empty_guard::check(checker, conditional),
        Expr::ListComp(comprehension) => {
            list_over_column::check_comprehension(checker, comprehension);
            let comprehension = Loop::Comprehension(expr, &comprehension.generators);
            column_loop::check(checker, comprehension);
            column_loop_to_long::check(checker, comprehension);
            index_loop::check(checker, comprehension);
            row_loop::check(checker, comprehension);
            zip_over_columns::check(checker, comprehension);
        }
        Expr::SetComp(comprehension) => {
            let comprehension = Loop::Comprehension(expr, &comprehension.generators);
            index_loop::check(checker, comprehension);
            row_loop::check(checker, comprehension);
            zip_over_columns::check(checker, comprehension);
        }
        Expr::DictComp(comprehension) => {
            let comprehension = Loop::Comprehension(expr, &comprehension.generators);
            column_loop::check(checker, comprehension);
            index_loop::check(checker, comprehension);
            row_loop::check(checker, comprehension);
            zip_over_columns::check(checker, comprehension);
        }
        Expr::Generator(generator) => {
            let comprehension = Loop::Comprehension(expr, &generator.generators);
            column_loop::check(checker, comprehension);
            index_loop::check(checker, comprehension);
            row_loop::check(checker, comprehension);
            zip_over_columns::check(checker, comprehension);
        }
        _ => {}
    }
}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    deprecated_in_pandas_3::check(checker, call);
    filter_before_frame::check(checker, call);
    frame_rebuilt_from_columns::check(checker, call);
    inline_column_list::check_call(checker, call);
    if is_pandas_function(checker, &call.func, "concat") {
        chunked_csv_concat::check(checker, call);
        concat_columns_unchecked::check(checker, call);
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        // `pivot_table(...)` after `from pandas import pivot_table`.
        groupby_lambda::check(checker, call);
        len_of_filter::check(checker, call);
        if checker.resolves_unambiguously_to_module(&call.func, "pandas") {
            check_pandas_function(checker, call);
        }
        return;
    };
    check_method(checker, call, attr.attr.as_str());
}

/// Dispatch the rules that look for one attribute, called on a frame or on a module.
fn check_method<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &str) {
    match method {
        "apply" => {
            apply_pd_series::check(checker, call);
            apply_axis_1::check(checker, call);
            groupby_apply::check(checker, call);
            groupby_apply_reads_key::check(checker, call);
            groupby_lambda::check(checker, call);
            rolling_apply::check(checker, call);
            check_value_callback(checker, call);
        }
        "map" => {
            aggregate_then_merge_back::check(checker, call);
            enumerate_map_encoding::check(checker, call);
            check_value_callback(checker, call);
        }
        "replace" => {
            enumerate_map_encoding::check(checker, call);
            replace_with_mapping::check(checker, call);
            str_replace_regex_default::check(checker, call);
        }
        "merge" => {
            aggregate_then_merge_back::check(checker, call);
            merge_on_both_indexes::check(checker, call);
            merge_without_on::check(checker, call);
        }
        "agg" | "aggregate" => {
            apply_axis_1::check(checker, call);
            groupby_lambda::check(checker, call);
            named_agg_lambda::check(checker, call);
            rolling_apply::check(checker, call);
        }
        "transform" => {
            apply_axis_1::check(checker, call);
            groupby_lambda::check(checker, call);
            groupby_lambda_arithmetic::check(checker, call);
            groupby_lambda_window::check(checker, call);
        }
        "pivot_table" => {
            groupby_lambda::check(checker, call);
            pivot_table_default_mean::check(checker, call);
        }
        "from_tuples" => multiindex_from_tuples::check(checker, call),
        "head" => {
            read_then_head::check_call(checker, call);
            sort_then_head::check_call(checker, call);
        }
        "tail" => sort_then_head::check_call(checker, call),
        "stack" => stack_dropna::check(checker, call),
        "query" => query_string::check(checker, call),
        "where" => nested_np_where::check(checker, call),
        "select_dtypes" => object_dtype_check::check_call(checker, call),
        "to_pickle" | "to_hdf" => pickle_or_hdf_storage::check(checker, call),
        "to_datetime" | "to_numeric" | "to_timedelta" | "is_object_dtype" | "read_pickle"
        | "read_hdf" | "HDFStore" | "read_csv" | "read_table" | "read_json" | "DataFrame" => {
            check_pandas_function(checker, call);
        }
        "copy" => {
            copy_after_indexing::check(checker, call);
            copy_in_chain::check(checker, call);
        }
        "astype" => {
            concat_then_category::check(checker, call);
            copy_in_chain::check(checker, call);
            silent_dtype_coercion::check(checker, call);
            strftime_date_part::check(checker, call);
        }
        "assign" => {
            assign_echo_keywords::check(checker, call);
            copy_in_chain::check(checker, call);
            lambda_in_assign::check_call(checker, call);
        }
        "reset_index" => {
            copy_in_chain::check(checker, call);
            groupby_then_reset_index::check(checker, call);
            stack_then_reset_index::check(checker, call);
        }
        "rename" => {
            copy_in_chain::check(checker, call);
            rename_after_agg::check(checker, call);
        }
        "set_index" | "fillna" | "drop" => copy_in_chain::check(checker, call),
        "filter" => {
            filter_items::check(checker, call);
            groupby_filter_lambda::check(checker, call);
        }
        "first" | "last" => groupby_first_skips_missing::check(checker, call),
        "groupby" => date_part_key::check(checker, call),
        "to_csv" => {
            csv_round_trip::check(checker, call);
            to_csv_append_header::check(checker, call);
            to_csv_index::check(checker, call);
        }
        "to_numpy" => astype_then_to_numpy::check(checker, call),
        "sum" | "mean" | "min" | "max" | "median" | "std" | "var" | "prod" | "count" | "any"
        | "all" | "sem" | "skew" | "kurt" => reduction_level_argument::check(checker, call),
        "reindex" => reindex_to_date_range::check(checker, call),
        "merge_asof" => merge_asof_unsorted::check(checker, call),
        "melt" => melt_default_names::check(checker, call),
        "plot" | "scatter" | "bar" | "hist" | "scatterplot" | "histplot" | "boxplot" => {
            matplotlib_on_frame::check(checker, call);
            plot_kind_argument::check(checker, call);
        }
        "contains" => literal_contains::check(checker, call),
        "unique" | "nunique" => level_values_unique::check(checker, call),
        "unstack" => unstack_without_fill::check(checker, call),
        _ => check_date_method(checker, call, method),
    }
}

/// Dispatch the rules that look for one method of dates or of rows in time order.
fn check_date_method<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &str) {
    match method {
        "tz_localize" => {
            convert_then_drop_zone::check(checker, call);
            date_range_then_localize::check(checker, call);
            to_datetime_then_localize::check(checker, call);
            tz_localize_without_dst::check(checker, call);
        }
        "strftime" => {
            strftime_date_part::check(checker, call);
            text_time_key::check(checker, call);
        }
        "resample" => set_index_then_resample::check(checker, call),
        "rolling" => {
            integer_lag_on_datetime_index::check(checker, call);
            row_window_on_uneven_times::check(checker, call);
        }
        "shift" | "diff" | "pct_change" | "ewm" => {
            integer_lag_on_datetime_index::check(checker, call);
        }
        _ => {}
    }
}

/// Dispatch the rules that look for one function of pandas, called with or without `pd.`.
fn check_pandas_function<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    mixed_offsets_without_utc::check(checker, call);
    object_dtype_check::check_call(checker, call);
    pickle_or_hdf_storage::check(checker, call);
    read_csv_converters::check(checker, call);
    read_csv_slow_option::check(checker, call);
    read_json_lines_engine::check(checker, call);
    silent_dtype_coercion::check(checker, call);
    strftime_round_trip::check(checker, call);
    timedelta_per_value::check_text(checker, call);
}

/// Dispatch the rules that read a single callback given to `apply` or `map`.
fn check_value_callback<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(site) = ValueCallback::from_call(call) else {
        return;
    };
    apply_arithmetic::check(checker, &site);
    apply_cast::check(checker, &site);
    apply_comparison::check(checker, &site);
    apply_condition::check(checker, &site);
    apply_date_expression::check(checker, &site);
    apply_date_method::check(checker, &site);
    apply_date_part::check(checker, &site);
    apply_known_function::check(checker, &site);
    apply_math_function::check(checker, &site);
    apply_on_dates::check(checker, &site);
    apply_parse_date::check(checker, &site);
    apply_recomputes_aggregate::check(checker, &site);
    apply_text_method::check(checker, &site);
    lookup_per_row::check(checker, &site);
    timedelta_per_value::check(checker, &site);
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    object_dates::check(checker, attr);
}

/// A `for` statement, or a comprehension with its `for` clauses.
#[derive(Clone, Copy)]
pub enum Loop<'a> {
    For(&'a StmtFor),
    Comprehension(&'a Expr, &'a [Comprehension]),
}

impl<'a> Loop<'a> {
    pub fn range(self) -> TextRange {
        match self {
            Self::For(statement) => statement.range(),
            Self::Comprehension(expr, _) => expr.range(),
        }
    }

    /// Each target that is one plain name, with its iterable.
    pub fn names(self) -> impl Iterator<Item = (&'a str, &'a Expr)> {
        let (statement, generators) = match self {
            Self::For(statement) => (Some((&*statement.target, &*statement.iter)), &[][..]),
            Self::Comprehension(_, generators) => (None, generators),
        };
        statement
            .into_iter()
            .chain(
                generators
                    .iter()
                    .map(|clause| (&clause.target, &clause.iter)),
            )
            .filter_map(|(target, iter)| Some((target.as_name_expr()?.id.as_str(), iter)))
    }

    /// Returns `true` if `is_wanted` accepts an expression in the body or the comprehension.
    pub fn any(self, is_wanted: impl FnMut(&Expr) -> bool) -> bool {
        match self {
            Self::For(statement) => any_over_body(&statement.body, is_wanted),
            Self::Comprehension(expr, _) => any_over_expr(expr, is_wanted),
        }
    }
}

/// `receiver.apply(callback)` or `receiver.map(callback)` with exactly one positional argument.
#[derive(Clone, Copy)]
pub struct ValueCallback<'a> {
    pub call: &'a ExprCall,
    pub receiver: &'a Expr,
    pub is_map: bool,
    pub callback: &'a Expr,
    pub lambda: Option<ValueLambda<'a>>,
}

/// A lambda with one plain parameter.
#[derive(Clone, Copy)]
pub struct ValueLambda<'a> {
    pub parameter: &'a str,
    pub body: &'a Expr,
}

impl<'a> ValueCallback<'a> {
    fn from_call(call: &'a ExprCall) -> Option<Self> {
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return None;
        };
        let [callback] = call.arguments.args.as_ref() else {
            return None;
        };
        if !call.arguments.keywords.is_empty()
            || callback.is_starred_expr()
            || grouping_method(&attr.value).is_some()
        {
            return None;
        }
        let lambda = match callback {
            Expr::Lambda(lambda) => Some(ValueLambda {
                parameter: single_parameter(lambda)?,
                body: &lambda.body,
            }),
            _ => None,
        };
        Some(Self {
            call,
            receiver: &attr.value,
            is_map: attr.attr.as_str() == "map",
            callback,
            lambda,
        })
    }

    /// The function that receives each value: `f` in `map(f)` and in `map(lambda v: f(v))`.
    pub fn function(&self) -> Option<&'a Expr> {
        let Some(lambda) = self.lambda else {
            return Some(self.callback);
        };
        let Expr::Call(inner) = lambda.body else {
            return None;
        };
        let [argument] = inner.arguments.args.as_ref() else {
            return None;
        };
        (inner.arguments.keywords.is_empty()
            && is_name(argument, lambda.parameter)
            && !mentions_name(&inner.func, lambda.parameter))
        .then_some(inner.func.as_ref())
    }

    /// Returns `false` for a bare function given to `apply` on something other than a column taken
    /// by a text label, because `DataFrame.apply` hands the function whole columns.
    pub fn runs_per_value(&self) -> bool {
        self.lambda.is_some() || self.is_map || is_column(self.receiver)
    }

    /// Returns `true` for `df.index` and `df.columns`. An Index lacks `.dt`, `.index`, `.clip` and
    /// `.abs`.
    pub fn is_index(&self) -> bool {
        matches!(
            self.receiver,
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "index" | "columns")
        )
    }

    /// Source of the object that has the date parts and methods: `df["d"].dt`, or `df.index` itself.
    pub fn date_accessor(&self, checker: &Checker<'a>) -> String {
        let receiver = receiver_source(checker, self.call);
        if self.is_index() {
            receiver.to_string()
        } else {
            format!("{receiver}.dt")
        }
    }
}

/// `groupby` in `df.groupby("k")["a"]`, `rolling` in `s.rolling(3)` and similar.
///
/// The methods of such a receiver hand a callback a whole group or window and not one value.
pub fn grouping_method(receiver: &Expr) -> Option<&str> {
    match receiver {
        Expr::Subscript(subscript) => grouping_method(&subscript.value),
        Expr::Attribute(attr) => grouping_method(&attr.value),
        Expr::Call(_) => method_call(receiver)
            .map(|(attr, _)| attr.attr.as_str())
            .filter(|method| {
                matches!(
                    *method,
                    "groupby" | "rolling" | "expanding" | "ewm" | "resample"
                )
            }),
        _ => None,
    }
}

/// Returns `true` for `df.groupby("k")`, `df.groupby("k")["a"]` and `df.groupby("k").resample("D")`.
///
/// `df.groupby("k").sum()` is a frame again, and `rolling` gives windows.
pub fn is_grouped_by_key(receiver: &Expr) -> bool {
    match receiver {
        Expr::Subscript(subscript) => is_grouped_by_key(&subscript.value),
        Expr::Attribute(attr) => is_grouped_by_key(&attr.value),
        Expr::Call(_) => method_call(receiver).is_some_and(|(attr, _)| match attr.attr.as_str() {
            "groupby" => true,
            "resample" => is_grouped_by_key(&attr.value),
            _ => false,
        }),
        _ => false,
    }
}

impl<'a> ValueLambda<'a> {
    pub fn is_parameter(&self, expr: &Expr) -> bool {
        is_name(expr, self.parameter)
    }

    pub fn mentions_parameter(&self, expr: &Expr) -> bool {
        mentions_name(expr, self.parameter)
    }

    /// Source of the lambda body with `column` in place of the parameter, and the number of places.
    pub fn body_on_column(&self, checker: &Checker<'a>, column: &str) -> (String, usize) {
        substitute(checker, self.body, |expr| {
            self.is_parameter(expr).then(|| column.to_string())
        })
    }

    /// The method and arguments when the body is `parameter.method(...)`.
    pub fn method_call(&self) -> Option<(&'a str, &'a Arguments)> {
        self.method_call_in(self.body)
    }

    pub fn method_call_in(&self, expr: &'a Expr) -> Option<(&'a str, &'a Arguments)> {
        let Expr::Call(inner) = expr else {
            return None;
        };
        let Expr::Attribute(attr) = inner.func.as_ref() else {
            return None;
        };
        self.is_parameter(&attr.value)
            .then_some((attr.attr.as_str(), &inner.arguments))
    }

    pub fn is_used_in_arguments(&self, arguments: &Arguments) -> bool {
        arguments
            .iter_source_order()
            .any(|argument| self.mentions_parameter(argument.value()))
    }
}

/// The parameter name of a lambda that takes one plain parameter without a default.
pub fn single_parameter(lambda: &ExprLambda) -> Option<&str> {
    let parameters = lambda.parameters.as_deref()?;
    let [parameter] = parameters.args.as_slice() else {
        return None;
    };
    (parameters.len() == 1 && parameter.default.is_none())
        .then(|| parameter.parameter.name.as_str())
}

/// The parameter and the body of a lambda with one plain parameter.
pub fn value_lambda(lambda: &ExprLambda) -> Option<ValueLambda<'_>> {
    Some(ValueLambda {
        parameter: single_parameter(lambda)?,
        body: &lambda.body,
    })
}

/// The method in `lambda v: v.max()`.
pub fn reduction_in_lambda(function: &Expr) -> Option<&str> {
    let value = value_lambda(function.as_lambda_expr()?)?;
    let (reduced, method) = method_without_arguments(value.body)?;
    value.is_parameter(reduced).then_some(method)
}

/// `max` in `np.max`.
pub fn numpy_member<'a>(checker: &Checker<'a>, function: &'a Expr) -> Option<&'a str> {
    match qualified_in(checker, function, "numpy")?.segments() {
        [_, member] => Some(*member),
        _ => None,
    }
}

pub fn is_name(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Name(found) if found.id.as_str() == name)
}

pub fn mentions_name(expr: &Expr, name: &str) -> bool {
    any_over_expr(expr, |inner| is_name(inner, name))
}

/// Returns `true` if one of `words` is a word of the variable name, as `df` is in `df`, `raw_df` and
/// `df2`.
///
/// For an attribute only a word after an underscore counts: `self.raw_df`, but not `config.index`.
pub fn has_name_word(expr: &Expr, words: &[&str]) -> bool {
    let (name, skipped) = match expr {
        Expr::Name(name) => (name.id.as_str(), 0),
        Expr::Attribute(attr) => (attr.attr.as_str(), 1),
        _ => return false,
    };
    name.split('_').skip(skipped).any(|word| {
        let word = word
            .find(|character: char| character.is_ascii_digit())
            .map_or(word, |digit| &word[..digit]);
        words.iter().any(|wanted| wanted.eq_ignore_ascii_case(word))
    })
}

/// Returns `true` if `name` can be a keyword argument.
pub fn is_identifier(name: &str) -> bool {
    let Ok(length) = TextSize::try_from(name.len()) else {
        return false;
    };
    let range = TextRange::up_to(length);
    SimpleTokenizer::new(name, range)
        .next()
        .is_some_and(|token| token.kind == SimpleTokenKind::Name && token.range == range)
        && !matches!(name, "True" | "False" | "None")
}

/// Returns `true` for a subscript with a text label, such as `df["a"]`.
pub fn is_string_subscript(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Subscript(sub) if matches!(sub.slice.as_ref(), Expr::StringLiteral(_))
    )
}

/// Returns `true` for a whole number without a sign.
pub fn is_integer_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if matches!(number.value, Number::Int(_)))
}

/// Returns `true` for a column taken by a text label: `df["a"]`, `df[f"{name}_x"]` or, on a frame
/// with a column `MultiIndex`, `df["a", "b"]`.
pub fn is_column(expr: &Expr) -> bool {
    let Expr::Subscript(subscript) = expr else {
        return false;
    };
    let label = match subscript.slice.as_ref() {
        Expr::Tuple(tuple) if !tuple.parenthesized => tuple.elts.first(),
        slice => Some(slice),
    };
    matches!(label, Some(Expr::StringLiteral(_) | Expr::FString(_)))
}

/// Returns `true` if evaluating `expr` twice is free of call/mutation side effects (e.g.
/// `df["pair"]`, `self.df["pair"]`, not `next(frames)["pair"]`).
pub fn is_repeatable_receiver(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_)
        | Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::Attribute(attr) => is_repeatable_receiver(&attr.value),
        Expr::Subscript(sub) => {
            is_repeatable_receiver(&sub.value) && is_repeatable_receiver(&sub.slice)
        }
        Expr::Tuple(tuple) => tuple.elts.iter().all(is_repeatable_receiver),
        _ => false,
    }
}

/// Like [`is_repeatable_receiver`], and also accepts lists, slices, masks and arithmetic, which
/// build a new value each time and change nothing.
pub fn is_repeatable(expr: &Expr) -> bool {
    match expr {
        Expr::Attribute(attr) => is_repeatable(&attr.value),
        Expr::Subscript(subscript) => {
            is_repeatable(&subscript.value) && is_repeatable(&subscript.slice)
        }
        Expr::List(list) => list.elts.iter().all(is_repeatable),
        Expr::Tuple(tuple) => tuple.elts.iter().all(is_repeatable),
        Expr::Slice(slice) => [&slice.lower, &slice.upper, &slice.step]
            .into_iter()
            .flatten()
            .all(|bound| is_repeatable(bound)),
        Expr::Compare(compare) => compare.operands.iter().all(is_repeatable),
        Expr::BinOp(binary) => is_repeatable(&binary.left) && is_repeatable(&binary.right),
        Expr::UnaryOp(unary) => is_repeatable(&unary.operand),
        _ => is_repeatable_receiver(expr),
    }
}

/// Returns `true` if a fix may write `receiver` in `uses` places. With no place the callback
/// ignores its value, so there is no column expression to write.
pub fn can_write_receiver(receiver: &Expr, uses: usize) -> bool {
    uses == 1 || (uses > 1 && is_repeatable_receiver(receiver))
}

/// Split `receiver.method(arguments)`.
pub fn method_call(expr: &Expr) -> Option<(&ExprAttribute, &Arguments)> {
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    Some((attr, &call.arguments))
}

/// Split `receiver.method()` into the receiver and the method name.
pub fn method_without_arguments(expr: &Expr) -> Option<(&Expr, &str)> {
    let (attr, arguments) = method_call(expr)?;
    arguments
        .is_empty()
        .then_some((attr.value.as_ref(), attr.attr.as_str()))
}

/// The method and the format in `s.dt.strftime(format)`.
pub fn formatted_dates(expr: &Expr) -> Option<(&ExprAttribute, &Expr)> {
    let (strftime, arguments) = method_call(expr)?;
    let accessor = strftime.value.as_attribute_expr()?;
    let format = arguments
        .find_argument_value("date_format", 0)
        .filter(|_| arguments.len() == 1)?;
    (strftime.attr.as_str() == "strftime" && accessor.attr.as_str() == "dt")
        .then_some((strftime, format))
}

/// Split `value[index]`. `value[a, b]` has two indexes, so it gives `None`.
pub fn single_index(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let Expr::Subscript(subscript) = expr else {
        return None;
    };
    let has_many = matches!(
        subscript.slice.as_ref(),
        Expr::Tuple(tuple) if !tuple.parenthesized
    );
    (!has_many).then_some((subscript.value.as_ref(), subscript.slice.as_ref()))
}

/// `frame[mask]` or `frame.loc[mask]`.
#[derive(Clone, Copy)]
pub struct RowSelection<'a> {
    pub frame: &'a Expr,
    pub mask: &'a Expr,
    /// The node around `frame`.
    parent: AnyNodeRef<'a>,
}

impl<'a> RowSelection<'a> {
    pub fn from_subscript(subscript: &'a ExprSubscript) -> Option<Self> {
        let mask = subscript.slice.as_ref();
        if !is_mask(mask) {
            return None;
        }
        let (frame, parent) = match subscript.value.as_ref() {
            Expr::Attribute(attr) if attr.attr.as_str() == "loc" => {
                (attr.value.as_ref(), attr.into())
            }
            frame => (frame, subscript.into()),
        };
        Some(Self {
            frame,
            mask,
            parent,
        })
    }

    /// `year` in `frame.index.year`.
    pub fn index_part(self, expr: &'a Expr) -> Option<&'a str> {
        let part = expr.as_attribute_expr()?;
        let index = part.value.as_attribute_expr()?;
        (index.attr.as_str() == "index"
            && ComparableExpr::from(&index.value) == ComparableExpr::from(self.frame))
        .then_some(part.attr.as_str())
    }

    /// Source of the frame, including its parentheses.
    pub fn frame_source(self, checker: &Checker<'a>) -> &'a str {
        checker.slice(range_in_parent(checker, self.frame, self.parent))
    }
}

/// `argument` in `name(argument)`, where `name` is a builtin.
pub fn builtin_argument<'a>(checker: &Checker<'_>, expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let ([argument], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    checker
        .semantic()
        .match_builtin_expr(&call.func, name)
        .then_some(argument)
}

/// Returns `true` if `function` is the function `name` of pandas.
pub fn is_pandas_function(checker: &Checker<'_>, function: &Expr, name: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(function, &["pandas", name])
        && checker.resolves_unambiguously_to_module(function, "pandas")
}

/// Returns `true` if `arguments` has `axis=1` or `axis="columns"`.
pub fn has_column_axis(arguments: &Arguments) -> bool {
    arguments
        .find_keyword("axis")
        .is_some_and(|axis| match &axis.value {
            Expr::NumberLiteral(number) => {
                matches!(&number.value, Number::Int(axis) if *axis == Int::ONE)
            }
            Expr::StringLiteral(axis) => axis.value.to_str() == "columns",
            _ => false,
        })
}

/// Returns `true` for a row mask: a comparison, `&`, `|`, `^` or `~`, or a method such as `isin`.
pub fn is_mask(expr: &Expr) -> bool {
    match expr {
        Expr::Compare(_) => true,
        Expr::BinOp(binary) => matches!(
            binary.op,
            Operator::BitAnd | Operator::BitOr | Operator::BitXor
        ),
        Expr::UnaryOp(unary) => unary.op == UnaryOp::Invert,
        Expr::Call(call) => matches!(
            call.func.as_ref(),
            Expr::Attribute(attr) if matches!(
                attr.attr.as_str(),
                "isin"
                    | "isna"
                    | "isnull"
                    | "notna"
                    | "notnull"
                    | "between"
                    | "duplicated"
                    | "contains"
                    | "startswith"
                    | "endswith"
                    | "match"
                    | "fullmatch"
            )
        ),
        _ => false,
    }
}

/// `np.nan`, `pd.NA`, `pd.NaT`, `math.nan` or `float("nan")`.
pub fn is_missing<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if let Expr::Call(call) = expr {
        return checker.semantic().match_builtin_expr(&call.func, "float")
            && call.arguments.keywords.is_empty()
            && matches!(
                call.arguments.args.as_ref(),
                [Expr::StringLiteral(text)] if matches!(text.value.to_str(), "nan" | "NaN")
            );
    }
    [
        ("numpy", &["nan", "NaN", "NAN"][..]),
        ("pandas", &["NA", "NaT"]),
        ("math", &["nan"]),
    ]
    .iter()
    .any(|(module, members)| {
        qualified_in(checker, expr, module)
            .is_some_and(|name| matches!(name.segments(), [_, member] if members.contains(member)))
    })
}

/// Returns `true` for a name that the file shows holds a dict: every binding in the scope that
/// owns it is a dict value or has a dict annotation.
pub fn is_dict_name(checker: &Checker<'_>, expr: &Expr) -> bool {
    let semantic = checker.semantic();
    let Expr::Name(name) = expr else {
        return false;
    };
    let Some(binding) = semantic.resolve_name(name).map(|id| semantic.binding(id)) else {
        return false;
    };
    semantic.scopes[binding.scope]
        .get_all(name.id.as_str())
        .map(|id| semantic.binding(id))
        .filter(|binding| !matches!(binding.kind, BindingKind::Annotation))
        .all(|binding| typing::is_dict(binding, semantic) || is_mapping(checker, binding))
}

/// `defaultdict`, `OrderedDict` and the abstract mappings, which `typing::is_dict` does not know.
fn is_mapping(checker: &Checker<'_>, binding: &Binding<'_>) -> bool {
    let semantic = checker.semantic();
    let names_mapping = |expr: &Expr| {
        semantic
            .resolve_qualified_name(map_subscript(expr))
            .is_some_and(|name| {
                matches!(
                    name.segments(),
                    [
                        "collections" | "typing",
                        "defaultdict"
                            | "DefaultDict"
                            | "OrderedDict"
                            | "Mapping"
                            | "MutableMapping"
                    ] | ["collections", "abc", "Mapping" | "MutableMapping"]
                )
            })
    };
    match (&binding.kind, binding.statement(semantic)) {
        (BindingKind::Assignment, Some(Stmt::Assign(assign))) => {
            matches!(assign.targets.as_slice(), [Expr::Name(_)])
                && matches!(assign.value.as_ref(), Expr::Call(call) if names_mapping(&call.func))
        }
        (BindingKind::Assignment, Some(Stmt::AnnAssign(assign))) => {
            names_mapping(&assign.annotation)
        }
        (BindingKind::Argument, Some(Stmt::FunctionDef(function))) => function
            .parameters
            .iter_non_variadic_params()
            .find(|parameter| parameter.identifier() == binding.range)
            .and_then(|parameter| parameter.annotation())
            .is_some_and(names_mapping),
        _ => false,
    }
}

/// `rows = []` and a loop right after it that only runs `rows.append(value)`.
pub struct CollectingLoop<'a> {
    /// The statement `rows = []`.
    pub start: &'a Stmt,
    pub list: &'a str,
    /// The `[]`.
    pub empty: &'a Expr,
    pub value: &'a Expr,
    /// The statement after the loop.
    pub next: Option<&'a Stmt>,
}

/// Read `statement`, the current statement, as a [`CollectingLoop`] that one expression can
/// replace: nothing reads the loop variables afterwards.
pub fn collecting_loop<'a>(
    checker: &Checker<'a>,
    statement: &'a StmtFor,
) -> Option<CollectingLoop<'a>> {
    let [Stmt::Expr(only)] = statement.body.as_slice() else {
        return None;
    };
    let (append, arguments) = method_call(&only.value)?;
    let ([value], []) = (arguments.args.as_ref(), arguments.keywords.as_ref()) else {
        return None;
    };
    let semantic = checker.semantic();
    let suite = enclosing_suite(
        checker,
        semantic.current_statement(),
        semantic.current_statement_id()?,
    )?;
    let start = suite.previous_sibling()?;
    let (list, empty) = match start {
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [target] => (target, assign.value.as_ref()),
            _ => return None,
        },
        Stmt::AnnAssign(assign) => (assign.target.as_ref(), assign.value.as_deref()?),
        _ => return None,
    };
    let list = list.as_name_expr()?.id.as_str();
    let is_plain_start = empty.as_list_expr().is_some_and(ExprList::is_empty)
        && empty.end() == start.end()
        && append.attr.as_str() == "append"
        && is_name(&append.value, list);
    let has_one_result = !statement.is_async
        && statement.orelse.is_empty()
        && !value.is_starred_expr()
        && !binds_or_suspends(value)
        && !mentions_name(value, list)
        && !mentions_name(&statement.iter, list)
        && !is_target_read_after(checker, statement);
    (is_plain_start && has_one_result).then(|| CollectingLoop {
        start,
        list,
        empty,
        value,
        next: suite.next_sibling(),
    })
}

/// Every call of the pandas function `reader`, such as `read_csv`, with the same path.
///
/// A literal path is the same file anywhere in the module. Another expression can mean another file
/// elsewhere, so both calls must be in one function or both at module level.
pub fn reads_of_path<'a>(checker: &Checker<'a>, path: &'a Expr, reader: &str) -> Vec<&'a ExprCall> {
    let function = checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_function_def_stmt);
    let mut scan = PathScan::default();
    if path.is_string_literal_expr() {
        scan.visit_body(checker.module_body());
    } else if let Some(function) = function {
        scan.skips_functions = true;
        scan.visit_body(&function.body);
    } else {
        scan.skips_functions = true;
        scan.visit_body(checker.module_body());
    }
    let path = ComparableExpr::from(path);
    scan.calls
        .into_iter()
        .filter(|call| {
            call.arguments
                .args
                .first()
                .is_some_and(|read| ComparableExpr::from(read) == path)
                && is_pandas_function(checker, &call.func, reader)
        })
        .collect()
}

#[derive(Default)]
struct PathScan<'a> {
    skips_functions: bool,
    calls: Vec<&'a ExprCall>,
    texts: Vec<&'a Expr>,
}

impl<'a> Visitor<'a> for PathScan<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if !(self.skips_functions && stmt.is_function_def_stmt()) {
            visitor::walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(call) => self.calls.push(call),
            Expr::StringLiteral(_) => self.texts.push(expr),
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

/// Write and read Parquet, and give the file the matching suffix in place of one of `suffixes`.
///
/// This needs every use of the path to be one of these calls, because other code, such as
/// `path.unlink()` or `open("clean.csv")`, would look for the old file.
pub fn store_as_parquet<'a>(
    checker: &Checker<'a>,
    write: &'a ExprCall,
    path: &'a Expr,
    reads: &[&'a ExprCall],
    suffixes: &[&str],
) -> Option<Fix> {
    let writer = write.func.as_attribute_expr()?;
    // A Series has no `to_parquet`.
    if is_column(&writer.value) {
        return None;
    }
    let mut uses = vec![path.range()];
    for read in reads {
        uses.push(read.arguments.args.first()?.range());
    }
    let (path_source, name_edit) = parquet_path(checker, path, &mut uses, suffixes)?;
    let mut edits = vec![
        Edit::range_replacement("to_parquet".to_string(), writer.attr.range()),
        whole_arguments(checker, &write.arguments, &path_source)?,
    ];
    for read in reads {
        let reader = read.func.as_attribute_expr()?;
        edits.push(Edit::range_replacement(
            "read_parquet".to_string(),
            reader.attr.range(),
        ));
        edits.push(whole_arguments(checker, &read.arguments, &path_source)?);
    }
    edits.extend(name_edit);
    let mut edits = edits.into_iter();
    Some(Fix::unsafe_edits(edits.next()?, edits))
}

fn whole_arguments(checker: &Checker<'_>, arguments: &Arguments, path: &str) -> Option<Edit> {
    (!has_comment(checker, arguments.range()))
        .then(|| Edit::range_replacement(format!("({path})"), arguments.range()))
}

/// Source of the path for the new calls, and the edit where a variable gets the path.
fn parquet_path<'a>(
    checker: &Checker<'a>,
    path: &'a Expr,
    uses: &mut Vec<TextRange>,
    suffixes: &[&str],
) -> Option<(String, Option<Edit>)> {
    let (mut found, result) = match path {
        Expr::StringLiteral(literal) => {
            let mut scan = PathScan::default();
            scan.visit_body(checker.module_body());
            let same: Vec<TextRange> = scan
                .texts
                .into_iter()
                .filter(
                    |text| matches!(text, Expr::StringLiteral(text) if text.value.to_str() == literal.value.to_str()),
                )
                .map(Ranged::range)
                .collect();
            (same, (parquet_suffix(checker.slice(path), suffixes)?, None))
        }
        Expr::Name(name) => {
            let semantic = checker.semantic();
            let name = name.id.as_str();
            let read = reads_of_local(checker, name)?
                .into_iter()
                .map(|id| semantic.reference(id).range())
                .collect();
            let binding = semantic.binding(semantic.current_scope().get(name)?);
            let Some(Stmt::Assign(assign)) = binding.statement(semantic) else {
                return None;
            };
            if assign.targets.len() != 1 {
                return None;
            }
            let text = path_filename_literal(&assign.value)?;
            let edit = Edit::range_replacement(
                parquet_suffix(checker.slice(text), suffixes)?,
                text.range(),
            );
            (read, (name.to_string(), Some(edit)))
        }
        _ => return None,
    };
    let by_start = |range: &TextRange| range.start();
    found.sort_by_key(by_start);
    uses.sort_by_key(by_start);
    (found == *uses).then_some(result)
}

/// Extract the filename string literal from recognized path constructions only
/// (`"a.csv"`, `Path("a.csv")`, `dir / "a.csv"`, `os.path.join(..., "a.csv")`).
fn path_filename_literal(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::StringLiteral(_) => Some(expr),
        Expr::BinOp(binary) if binary.op == Operator::Div => binary
            .right
            .is_string_literal_expr()
            .then_some(&binary.right),
        Expr::Call(call) if call.arguments.keywords.is_empty() => {
            let callee_name = match call.func.as_ref() {
                Expr::Name(n) => n.id.as_str(),
                Expr::Attribute(a) => a.attr.as_str(),
                _ => return None,
            };
            match callee_name {
                "Path" | "PurePath" | "PosixPath" | "WindowsPath" | "PurePosixPath"
                | "PureWindowsPath" => {
                    let last = call.arguments.args.last()?;
                    last.is_string_literal_expr().then_some(last)
                }
                "join" => {
                    let last = call.arguments.args.last()?;
                    last.is_string_literal_expr().then_some(last)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// `"clean.csv"` -> `"clean.parquet"`.
fn parquet_suffix(literal: &str, suffixes: &[&str]) -> Option<String> {
    let stem = literal.strip_suffix(['"', '\''])?;
    let quote = &literal[stem.len()..];
    let name = suffixes
        .iter()
        .find_map(|suffix| stem.strip_suffix(suffix))?;
    Some(format!("{name}.parquet{quote}"))
}

/// Every read of a variable that the current scope assigns exactly once.
pub fn reads_of_local(checker: &Checker<'_>, name: &str) -> Option<Vec<ResolvedReferenceId>> {
    let semantic = checker.semantic();
    let mut bindings = semantic
        .current_scope()
        .get_all(name)
        .map(|id| semantic.binding(id));
    let binding = bindings.next()?;
    (bindings.next().is_none() && matches!(binding.kind, BindingKind::Assignment))
        .then(|| binding.references().collect())
}

/// The statement `frame = pd.DataFrame(...)` right before `statement`, the loop around the current
/// statement.
pub fn frame_before_loop<'a>(
    checker: &Checker<'a>,
    statement: &'a Stmt,
    frame: &Expr,
) -> Option<(&'a Stmt, &'a ExprCall)> {
    let loop_id = checker.semantic().current_statement_parent_id()?;
    let previous = enclosing_suite(checker, statement, loop_id)?.previous_sibling()?;
    let Stmt::Assign(assign) = previous else {
        return None;
    };
    let ([target], Expr::Call(call)) = (assign.targets.as_slice(), assign.value.as_ref()) else {
        return None;
    };
    (ComparableExpr::from(target) == ComparableExpr::from(frame)
        && is_pandas_function(checker, &call.func, "DataFrame"))
    .then_some((previous, call))
}

/// Returns `true` if `expr` holds an expression that is written like `wanted`.
pub fn mentions(expr: &Expr, wanted: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        ComparableExpr::from(inner) == ComparableExpr::from(wanted)
    })
}

/// The statements next to `statement`, which is the statement with the id `statement_id`.
pub fn enclosing_suite<'a>(
    checker: &Checker<'a>,
    statement: &'a Stmt,
    statement_id: NodeId,
) -> Option<EnclosingSuite<'a>> {
    match checker.semantic().parent_statement(statement_id) {
        Some(parent) => traversal::suite(statement, parent),
        None => EnclosingSuite::new(checker.module_body(), statement.into()),
    }
}

/// An unsafe fix that writes `text` in place of `range`, unless that would drop a comment.
pub fn replacement(checker: &Checker<'_>, range: TextRange, text: String) -> Option<Fix> {
    if has_comment(checker, range) {
        return None;
    }
    let text = pad_adjacent_identifiers(checker.source(), range, text);
    Some(Fix::unsafe_edit(Edit::range_replacement(text, range)))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn pad_adjacent_identifiers(source: &str, range: TextRange, mut text: String) -> String {
    let start = usize::from(range.start());
    let prev_ident = start > 0
        && source
            .as_bytes()
            .get(start - 1)
            .is_some_and(|&b| is_ident_byte(b));
    let first_ident = text.as_bytes().first().is_some_and(|&b| is_ident_byte(b));
    if prev_ident && first_ident {
        text.insert(0, ' ');
    }
    let end = usize::from(range.end());
    let last_ident = text.as_bytes().last().is_some_and(|&b| is_ident_byte(b));
    let next_ident = source
        .as_bytes()
        .get(end)
        .is_some_and(|&b| is_ident_byte(b));
    if last_ident && next_ident {
        text.push(' ');
    }
    text
}

/// An unsafe fix that writes `code` in place of `method` and everything after it up to `end`, as in
/// `df.nsmallest(5, "a")` for `df.sort_values("a").head(5)`.
///
/// The fix is withheld when it would drop a comment or one parenthesis of a pair.
pub fn chain_replacement(
    checker: &Checker<'_>,
    method: &ExprAttribute,
    end: TextSize,
    code: String,
) -> Option<Fix> {
    chain_edit(checker, method, end, code).map(Fix::unsafe_edit)
}

/// The edit of [`chain_replacement`].
pub fn chain_edit(
    checker: &Checker<'_>,
    method: &ExprAttribute,
    end: TextSize,
    code: String,
) -> Option<Edit> {
    let range = TextRange::new(method.attr.start(), end);
    (has_balanced_brackets(checker, range) && !has_comment(checker, range)).then(|| {
        let code = pad_adjacent_identifiers(checker.source(), range, code);
        Edit::range_replacement(code, range)
    })
}

/// Returns `false` if `range` closes a bracket that it does not open.
pub fn has_balanced_brackets(checker: &Checker<'_>, range: TextRange) -> bool {
    let mut depth = 0_u32;
    for token in checker.tokens().in_range(range) {
        match token.kind() {
            TokenKind::Lpar | TokenKind::Lsqb | TokenKind::Lbrace => depth += 1,
            TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace => {
                let Some(outer) = depth.checked_sub(1) else {
                    return false;
                };
                depth = outer;
            }
            _ => {}
        }
    }
    true
}

/// An unsafe fix that deletes `range`, unless that would drop a comment.
pub fn deletion(checker: &Checker<'_>, range: TextRange) -> Option<Fix> {
    (!has_comment(checker, range)).then(|| Fix::unsafe_edit(Edit::range_deletion(range)))
}

pub fn has_comment(checker: &Checker<'_>, range: TextRange) -> bool {
    checker
        .tokens()
        .in_range(range)
        .iter()
        .any(|token| token.kind() == TokenKind::Comment)
}

/// Returns `true` if a line that ends inside `range` ends in a backslash.
pub fn has_line_continuation(checker: &Checker<'_>, range: TextRange) -> bool {
    backslash_in_range(
        checker.indexer().continuation_line_starts(),
        checker.source(),
        range,
    )
}

fn backslash_in_range(starts: &[TextSize], source: &str, range: TextRange) -> bool {
    if starts.is_empty() {
        return false;
    }
    let idx =
        starts.partition_point(|&start| source.line_end(start) - TextSize::from(1) < range.start());
    starts
        .get(idx)
        .is_some_and(|&start| range.contains(source.line_end(start) - TextSize::from(1)))
}

use crate::edits::has_trailing_comma;

/// Test files, `conftest.py` and everything below a `tests` folder.
pub fn is_test_path(path: &Path) -> bool {
    let in_tests = path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "tests"));
    in_tests
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".py"))
            .is_some_and(|stem| {
                stem == "conftest" || stem.starts_with("test_") || stem.ends_with("_test")
            })
}

/// Returns `true` if each argument is a literal, without `*args` or `**kwargs`.
pub fn has_only_literals(arguments: &Arguments) -> bool {
    arguments.args.iter().all(Expr::is_literal_expr)
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.is_some() && keyword.value.is_literal_expr())
}

/// Returns `false` for a call with `*args` or `**kwargs`, which can hold any argument.
pub fn lists_every_argument(arguments: &Arguments) -> bool {
    !arguments.args.iter().any(Expr::is_starred_expr)
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.is_some())
}

/// An unsafe fix that gives `call` one more argument and deletes `rest`, the code after the call
/// that did the same.
pub fn add_argument(
    checker: &Checker<'_>,
    call: &ExprCall,
    argument: &str,
    rest: TextRange,
) -> Option<Fix> {
    let end = last_argument_end(checker, &call.arguments)?;
    (!has_comment(checker, rest)).then(|| {
        Fix::unsafe_edits(
            Edit::insertion(format!(", {argument}"), end),
            [Edit::range_deletion(rest)],
        )
    })
}

/// An unsafe fix that gives a call one more argument after the ones that it has.
pub fn append_argument(
    checker: &Checker<'_>,
    arguments: &Arguments,
    argument: &str,
) -> Option<Fix> {
    let edit = if arguments.is_empty() {
        Edit::insertion(argument.to_string(), arguments.inner_range().start())
    } else {
        Edit::insertion(
            format!(", {argument}"),
            last_argument_end(checker, arguments)?,
        )
    };
    Some(Fix::unsafe_edit(edit))
}

/// Where another argument can follow the last one.
pub fn last_argument_end(checker: &Checker<'_>, arguments: &Arguments) -> Option<TextSize> {
    match arguments.iter_source_order().last()? {
        // A generator without its own parentheses must be the only argument.
        ArgOrKeyword::Arg(Expr::Generator(generator)) if !generator.parenthesized => None,
        ArgOrKeyword::Arg(argument) => {
            Some(range_in_parent(checker, argument, arguments.into()).end())
        }
        ArgOrKeyword::Keyword(keyword) => Some(keyword.end()),
    }
}

/// Source of `call`'s receiver, including its parentheses.
pub fn receiver_source<'a>(checker: &Checker<'a>, call: &ExprCall) -> &'a str {
    checker.slice(receiver_range(checker, call))
}

/// Source of `expr` with a method call to follow, in parentheses where it needs them.
pub fn source_as_receiver(checker: &Checker<'_>, expr: &Expr, parent: AnyNodeRef<'_>) -> String {
    let range = range_in_parent(checker, expr, parent);
    let source = checker.slice(range);
    let is_primary = range != expr.range()
        || matches!(
            expr,
            Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_) | Expr::Call(_)
        );
    if is_primary {
        source.to_string()
    } else {
        format!("({source})")
    }
}

fn receiver_range(checker: &Checker<'_>, call: &ExprCall) -> TextRange {
    match call.func.as_ref() {
        Expr::Attribute(attr) => value_range(checker, attr),
        func => func.range(),
    }
}

/// Range of `value` in `value.attribute`, including its parentheses.
pub fn value_range(checker: &Checker<'_>, attr: &ExprAttribute) -> TextRange {
    range_in_parent(checker, &attr.value, attr.into())
}

/// Range of the `.method(...)` suffix on `call`, returning `None` when `call.func` itself is
/// parenthesized (e.g. `(df.loc[:, "a"].copy)()`) so suffix deletion cannot leave unmatched `(`.
pub fn method_suffix_range(checker: &Checker<'_>, call: &ExprCall) -> Option<TextRange> {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    (range_in_parent(checker, &call.func, call.into()) == call.func.range())
        .then(|| TextRange::new(value_range(checker, attr).end(), call.end()))
}

/// Returns `true` for the result of a `NumPy` call, or a name that holds nothing else.
pub fn is_numpy_value<'a>(checker: &Checker<'a>, value: &'a Expr) -> bool {
    is_numpy_call(checker, value)
        || checker.all_assignments_match(value, |assigned| is_numpy_call(checker, assigned))
}

/// `np.arange(3)` or a method of one, such as `np.arange(3).reshape(3, 1)`.
fn is_numpy_call<'a>(checker: &Checker<'a>, value: &'a Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    checker.resolves_unambiguously_to_module(&call.func, "numpy")
        || matches!(
            call.func.as_ref(),
            Expr::Attribute(attr) if is_numpy_call(checker, &attr.value)
        )
}

/// Range of a function from its `def` or `async def`.
pub fn range_without_decorators(checker: &Checker<'_>, function: &StmtFunctionDef) -> TextRange {
    let Some(decorator) = function.decorator_list.last() else {
        return function.range();
    };
    let header = TextRange::new(decorator.end(), function.name.start());
    let start = checker
        .tokens()
        .in_range(header)
        .iter()
        .find(|token| matches!(token.kind(), TokenKind::Def | TokenKind::Async))
        .map_or(function.start(), Ranged::start);
    TextRange::new(start, function.end())
}

/// Report `call` with an unsafe fix that replaces it.
///
/// `edits` holds the text for the whole call and an optional import. The fix is withheld when it
/// would drop a comment that sits outside the receiver.
pub fn report_rewrite(
    checker: &mut Checker<'_>,
    rule: &'static RuleMeta,
    call: &ExprCall,
    message: String,
    rewrite: Option<Rewrite>,
) {
    let replaced = TextRange::new(receiver_range(checker, call).end(), call.end());
    let fix = rewrite
        .filter(|_| !has_comment(checker, replaced))
        .map(|rewrite| {
            let text = pad_adjacent_identifiers(checker.source(), call.range(), rewrite.text);
            Fix::unsafe_edits(
                Edit::range_replacement(text, call.range()),
                rewrite.import.edit,
            )
            .isolate(rewrite.import.isolation)
        });
    checker.report_full(rule, rule.severity, call.range(), message, fix);
}

/// The text that replaces a call, and the import it needs.
pub struct Rewrite {
    pub text: String,
    pub(crate) import: ImportEdit,
}

impl From<String> for Rewrite {
    fn from(text: String) -> Self {
        Self {
            text,
            import: ImportEdit::default(),
        }
    }
}

/// Returns `true` when `expr` is proven to originate from a `pandas` constructor or reader call
/// (directly, through a subscript like `df["col"]`, or via unambiguous local assignment).
pub fn is_proven_pandas_receiver<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let direct = |candidate: &'a Expr| -> bool {
        let base = match candidate {
            Expr::Subscript(sub) => sub.value.as_ref(),
            other => other,
        };
        let Expr::Call(call) = base else {
            return false;
        };
        let Some(qname) = qualified_in(checker, &call.func, "pandas") else {
            return false;
        };
        matches!(
            qname.segments(),
            ["pandas", name]
                if matches!(
                    *name,
                    "DataFrame"
                        | "Series"
                        | "Index"
                        | "DatetimeIndex"
                        | "TimedeltaIndex"
                        | "PeriodIndex"
                        | "MultiIndex"
                        | "CategoricalIndex"
                        | "RangeIndex"
                        | "concat"
                        | "merge"
                        | "merge_asof"
                        | "merge_ordered"
                        | "pivot"
                        | "pivot_table"
                        | "crosstab"
                        | "melt"
                        | "date_range"
                        | "bdate_range"
                        | "period_range"
                        | "timedelta_range"
                ) || name.starts_with("read_")
        )
    };
    let root = match expr {
        Expr::Subscript(sub) => sub.value.as_ref(),
        other => other,
    };
    direct(expr) || checker.all_assignments_match(root, direct)
}

/// For callers outside this pack that cannot isolate their fixes.
pub fn module_member(
    checker: &Checker<'_>,
    module: &str,
    alias: &str,
    member: &str,
) -> Option<(String, Option<Edit>)> {
    let (name, import) = isolated_module_member(checker, module, alias, member)?;
    import.into_edits(checker, name)
}

/// How to write `module.member` at the current position, with the import edit that it needs.
///
/// Delegates to [`resolve_import`] and returns `None` when blocked by star imports, post-offset
/// bindings or edits, shadowing, `global`, or class-scope mangling collisions.
fn isolated_module_member(
    checker: &Checker<'_>,
    module: &str,
    alias: &str,
    member: &str,
) -> Option<(String, ImportEdit)> {
    let semantic = checker.semantic();
    let at = semantic
        .current_expression()
        .map_or_else(|| semantic.current_statement().start(), Ranged::start);
    resolve_import(
        checker,
        ImportTarget::ModuleMember {
            module,
            alias,
            member,
        },
        at,
    )
    .map(|(name, edit)| (name.into_owned(), edit))
}

/// Returns `true` for a name that `import` binds to a module, such as `requests`.
pub fn is_module_name(checker: &Checker<'_>, expr: &Expr) -> bool {
    let semantic = checker.semantic();
    expr.as_name_expr()
        .and_then(|name| semantic.resolve_name(name))
        .is_some_and(|id| {
            matches!(
                semantic.binding(id).kind,
                BindingKind::Import(_) | BindingKind::SubmoduleImport(_)
            )
        })
}

/// The qualified name of `expr` when it unambiguously refers to something in `module`.
pub fn qualified_in<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    module: &str,
) -> Option<QualifiedName<'a>> {
    if !checker.resolves_unambiguously_to_module(expr, module) {
        return None;
    }
    checker.semantic().resolve_qualified_name(expr)
}

/// Returns `true` if `expr` keeps its meaning when every node that `is_leaf` accepts becomes a
/// whole column: arithmetic, one comparison, and `NumPy` functions work value by value, whereas
/// `len(v)`, `v[0]`, `v and w` or `1 < v < 5` do not.
pub fn is_elementwise<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    lambda: ValueLambda<'a>,
    is_leaf: &dyn Fn(&'a Expr) -> bool,
) -> bool {
    if is_leaf(expr) || !lambda.mentions_parameter(expr) {
        return true;
    }
    let nested = |inner: &'a Expr| is_elementwise(checker, inner, lambda, is_leaf);
    match expr {
        Expr::UnaryOp(unary) => unary.op != UnaryOp::Not && nested(&unary.operand),
        // `"%d" % column` formats the column as one value.
        Expr::BinOp(binary) => {
            !binary.left.is_string_literal_expr() && nested(&binary.left) && nested(&binary.right)
        }
        Expr::Compare(compare) => match (compare.ops.as_ref(), compare.operands.as_ref()) {
            ([op], [left, right]) => is_value_comparison(*op) && nested(left) && nested(right),
            _ => false,
        },
        Expr::Call(inner) => {
            inner.arguments.keywords.is_empty()
                && inner.arguments.args.len() == 1
                && is_numpy_value_function(checker, &inner.func)
                && nested(&inner.arguments.args[0])
        }
        _ => false,
    }
}

/// Returns `true` for `<`, `<=`, `>`, `>=`, `==` and `!=`, which pandas applies value by value.
pub fn is_value_comparison(op: CmpOp) -> bool {
    !matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot)
}

/// Returns `true` for a `NumPy` function that takes one array and works value by value.
pub fn is_numpy_value_function<'a>(checker: &Checker<'a>, function: &'a Expr) -> bool {
    const FUNCTIONS: &[&str] = &[
        "abs",
        "absolute",
        "arccos",
        "arcsin",
        "arctan",
        "cbrt",
        "ceil",
        "cos",
        "cosh",
        "degrees",
        "exp",
        "expm1",
        "fabs",
        "floor",
        "isfinite",
        "isinf",
        "isnan",
        "log",
        "log10",
        "log1p",
        "log2",
        "negative",
        "radians",
        "reciprocal",
        "rint",
        "sign",
        "sin",
        "sinh",
        "sqrt",
        "square",
        "tan",
        "tanh",
        "trunc",
    ];
    qualified_in(checker, function, "numpy").is_some_and(
        |name| matches!(name.segments(), ["numpy", function] if FUNCTIONS.contains(function)),
    )
}

/// Parenthesize `text`, which replaces `call` and was built from `body`, when its place needs it:
/// as an operand, or when a line break in `body` relied on the brackets of the call.
pub fn column_expression(
    checker: &Checker<'_>,
    call: &ExprCall,
    body: &Expr,
    text: String,
) -> String {
    if is_operand(checker, call, body.is_compare_expr()) || has_bare_line_break(checker, body) {
        format!("({text})")
    } else {
        text
    }
}

/// Returns `true` if the current expression, `call`, is an operand that binds tighter than an
/// arithmetic expression or, with `for_comparison`, a comparison.
fn is_operand(checker: &Checker<'_>, call: &ExprCall, for_comparison: bool) -> bool {
    let Some(parent) = checker.semantic().current_expression_parent() else {
        return false;
    };
    let binds_tighter = match parent {
        Expr::BinOp(_)
        | Expr::Compare(_)
        | Expr::Attribute(_)
        | Expr::Subscript(_)
        | Expr::Await(_) => true,
        Expr::UnaryOp(unary) => for_comparison || unary.op != UnaryOp::Not,
        Expr::BoolOp(_) | Expr::Starred(_) => for_comparison,
        Expr::Call(outer) => outer.func.range() == call.range(),
        _ => false,
    };
    binds_tighter && parenthesized_range(call.into(), parent.into(), checker.tokens()).is_none()
}

fn has_bare_line_break(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut depth = 0_u32;
    for token in checker.tokens().in_range(expr.range()) {
        match token.kind() {
            TokenKind::Lpar | TokenKind::Lsqb | TokenKind::Lbrace => depth += 1,
            TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::NonLogicalNewline if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Source text for `range`, parenthesized if `expr` has a bare line break not already enclosed by
/// parentheses in `range`.
pub fn parenthesized_if_multiline(checker: &Checker<'_>, expr: &Expr, range: TextRange) -> String {
    let text = checker.slice(range);
    if has_bare_line_break(checker, expr) && range == expr.range() {
        format!("({text})")
    } else {
        text.to_string()
    }
}

/// Source of `expr` with every outermost node that `replacement` maps to a text replaced, and the
/// number of replaced nodes.
pub fn substitute<'a, F>(checker: &Checker<'a>, expr: &'a Expr, replacement: F) -> (String, usize)
where
    F: Fn(&'a Expr) -> Option<String>,
{
    let mut collector = Substitutions {
        replacement,
        found: Vec::new(),
    };
    collector.visit_expr(expr);
    let mut found = collector.found;
    // The visitor follows evaluation order, which differs from source order in `a if b else c`.
    found.sort_by_key(|(range, _)| range.start());

    let mut text = String::new();
    let mut position = expr.start();
    for (range, replacement) in &found {
        text.push_str(checker.slice(TextRange::new(position, range.start())));
        text.push_str(replacement);
        position = range.end();
    }
    text.push_str(checker.slice(TextRange::new(position, expr.end())));
    (text, found.len())
}

struct Substitutions<F> {
    replacement: F,
    found: Vec<(TextRange, String)>,
}

impl<'a, F> Visitor<'a> for Substitutions<F>
where
    F: Fn(&'a Expr) -> Option<String>,
{
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Some(text) = (self.replacement)(expr) {
            self.found.push((expr.range(), text));
        } else {
            visitor::walk_expr(self, expr);
        }
    }
}

/// Returns `true` if `expr` holds only numbers, arithmetic and nodes that `is_leaf` accepts.
pub fn is_arithmetic(expr: &Expr, is_leaf: &dyn Fn(&Expr) -> bool) -> bool {
    if is_leaf(expr) {
        return true;
    }
    match expr {
        Expr::NumberLiteral(_) => true,
        Expr::UnaryOp(unary) => {
            matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub)
                && is_arithmetic(&unary.operand, is_leaf)
        }
        Expr::BinOp(binary) => {
            matches!(
                binary.op,
                Operator::Add
                    | Operator::Sub
                    | Operator::Mult
                    | Operator::Div
                    | Operator::FloorDiv
                    | Operator::Mod
                    | Operator::Pow
            ) && is_arithmetic(&binary.left, is_leaf)
                && is_arithmetic(&binary.right, is_leaf)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use ruff_python_parser::parse_module;
    use ruff_source_file::LineRanges;
    use ruff_text_size::{TextRange, TextSize};

    use super::backslash_in_range;

    #[test]
    fn continuation_partition_point_matches_linear_on_all_boundaries() {
        let src = "\u{feff}x = 1 \\\n+ 2\ny = 3\nz = 4 \\\n+ 5\n";
        let parsed = parse_module(src).expect("valid python");
        let indexer = ruff_python_index::Indexer::from_tokens(parsed.tokens(), src);
        let starts = indexer.continuation_line_starts();
        assert_eq!(starts.len(), 2);

        for s in 0..=src.len() {
            if !src.is_char_boundary(s) {
                continue;
            }
            for e in s..=src.len() {
                if !src.is_char_boundary(e) {
                    continue;
                }
                let range = TextRange::new(
                    TextSize::try_from(s).expect("fits"),
                    TextSize::try_from(e).expect("fits"),
                );
                let via_linear = starts.iter().any(|&start| {
                    let backslash = src.line_end(start) - TextSize::from(1);
                    range.contains(backslash)
                });
                assert_eq!(
                    backslash_in_range(starts, src, range),
                    via_linear,
                    "mismatch for range {s}..{e}"
                );
            }
        }
    }
}
