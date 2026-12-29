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
use std::rc::Rc;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{any_over_body, any_over_expr, is_docstring_stmt, map_subscript};
use ruff_python_ast::identifier::Identifier;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::token::{TokenKind, parenthesized_range};
use ruff_python_ast::traversal::{self, EnclosingSuite};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    AnyNodeRef, ArgOrKeyword, Arguments, CmpOp, Comprehension, ExceptHandler, Expr, ExprAttribute,
    ExprCall, ExprLambda, ExprList, ExprName, ExprSubscript, Int, ModModule, Number, Operator,
    Pattern, Stmt, StmtFor, StmtFunctionDef, UnaryOp,
};
use ruff_python_semantic::analyze::typing;
use ruff_python_semantic::{
    Binding, BindingId, BindingKind, NodeId, ResolvedReferenceId, ScopeId, SemanticModel,
};
use ruff_python_trivia::{SimpleTokenKind, SimpleTokenizer};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::edits::{ImportEdit, ImportTarget, resolve_import};
use crate::registry::{FixSafety, RuleMeta};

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
pub fn check_module<'a>(checker: &mut Checker<'a>, module: &'a ModModule) {
    if checker.is_rule_enabled(&step_reads_later_column::RULE)
        || checker.is_rule_enabled(&step_joins_existing_column::RULE)
    {
        let _non_gen_cache = enter_non_gen_binding_cache();
        let analysis = PipelineAnalysis::analyze(checker, module);
        step_reads_later_column::check(checker, &analysis);
        step_joins_existing_column::check(checker, &analysis);
    }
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

/// `for target in iterable`, ready for a comprehension, when `statement` can become one.
///
/// An `async for` or an `else` cannot. Neither can a loop whose target is read after the loop, or
/// one in a class body, where a comprehension does not see the names of the class.
pub fn comprehension_clause(checker: &Checker<'_>, statement: &StmtFor) -> Option<String> {
    if statement.is_async
        || !statement.orelse.is_empty()
        || checker.semantic().current_scope().kind.is_class()
        || is_target_read_after(checker, statement)
        || binds_or_suspends(&statement.iter)
    {
        return None;
    }
    Some(format!(
        "for {} in {}",
        checker.slice(range_in_parent(
            checker,
            &statement.target,
            statement.into()
        )),
        iterable_source(checker, &statement.iter, statement.into())
    ))
}

/// Returns `true` if a variable that the loop binds is read outside the loop.
fn is_target_read_after(checker: &Checker<'_>, statement: &StmtFor) -> bool {
    any_over_expr(
        &statement.target,
        |expr| matches!(expr, Expr::Name(name) if is_read_outside(checker, name.id.as_str(), statement.range())),
    )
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

/// Source of the iterable of a loop, with parentheses where only a `for` statement can omit them.
pub fn iterable_source(checker: &Checker<'_>, iterable: &Expr, parent: AnyNodeRef<'_>) -> String {
    let range = range_in_parent(checker, iterable, parent);
    let source = checker.slice(range);
    let needs_parentheses = range == iterable.range()
        && match iterable {
            Expr::Tuple(tuple) => !tuple.parenthesized,
            Expr::If(_) | Expr::Lambda(_) => true,
            _ => false,
        };
    if needs_parentheses {
        format!("({source})")
    } else {
        source.to_string()
    }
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

/// Returns `true` for an expression that a comprehension cannot hold or would scope differently:
/// a walrus, `yield` or `await`.
pub fn binds_or_suspends(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        matches!(
            inner,
            Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Await(_)
        )
    })
}

/// Returns `true` if a read of `name`, as bound in the current scope, sits outside `range`.
pub fn is_read_outside(checker: &Checker<'_>, name: &str, range: TextRange) -> bool {
    let semantic = checker.semantic();
    semantic
        .current_scope()
        .get_all(name)
        .flat_map(|id| semantic.binding(id).references())
        .any(|id| !range.contains_range(semantic.reference(id).range()))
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

pub(crate) fn pad_adjacent_identifiers(source: &str, range: TextRange, mut text: String) -> String {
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

/// Returns `true` if the last argument has a comma after it.
pub fn has_trailing_comma(checker: &Checker<'_>, arguments: &Arguments) -> bool {
    checker
        .tokens()
        .in_range(arguments.inner_range())
        .iter()
        .rfind(|token| {
            !matches!(
                token.kind(),
                TokenKind::NonLogicalNewline | TokenKind::Comment
            )
        })
        .is_some_and(|token| token.kind() == TokenKind::Comma)
}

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
pub fn receiver_source<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> &'a str {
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

/// Range of `expr`, including the parentheses that it has inside `parent`.
pub fn range_in_parent(checker: &Checker<'_>, expr: &Expr, parent: AnyNodeRef<'_>) -> TextRange {
    parenthesized_range(expr.into(), parent, checker.tokens()).unwrap_or_else(|| expr.range())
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

/// Returns `true` if `expr` is rooted at an imported symbol or module other than `pandas`/`numpy`.
pub(crate) fn is_non_pandas_numpy_module(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut root = expr;
    while let Expr::Attribute(attr) = root {
        root = &attr.value;
    }
    let semantic = checker.semantic();
    let is_imported = root
        .as_name_expr()
        .and_then(|name| semantic.resolve_name(name))
        .is_some_and(|id| {
            matches!(
                semantic.binding(id).kind,
                BindingKind::Import(_)
                    | BindingKind::SubmoduleImport(_)
                    | BindingKind::FromImport(_)
            )
        });
    is_imported
        && !checker.resolves_unambiguously_to_module(root, "pandas")
        && !checker.resolves_unambiguously_to_module(root, "numpy")
}

/// Returns `true` if `name` resolves to an unshadowed Python builtin in `scope` and its ancestors.
pub(crate) fn is_unshadowed_builtin(
    checker: &Checker<'_>,
    name: &ExprName,
    scope: Option<ScopeId>,
) -> bool {
    let semantic = checker.semantic();
    let scope_id = scope.unwrap_or(semantic.scope_id);
    if semantic
        .scopes
        .ancestor_ids(scope_id)
        .any(|sid| semantic.scopes[sid].uses_star_imports())
    {
        return false;
    }
    if let Some(bid) = semantic.resolve_name(name) {
        return matches!(semantic.binding(bid).kind, BindingKind::Builtin);
    }
    semantic.has_builtin_binding(name.id.as_str())
        && semantic
            .scopes
            .ancestor_ids(scope_id)
            .all(|sid| semantic.scopes[sid].get(name.id.as_str()).is_none())
}

pub(crate) fn generators_may_mutate(generators: &[ruff_python_ast::Comprehension]) -> bool {
    generators
        .iter()
        .any(|g| g.is_async || !is_name_only_comp_target(&g.target))
}

pub(crate) fn is_name_only_comp_target(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::Tuple(t) => t.elts.iter().all(is_name_only_comp_target),
        Expr::List(l) => l.elts.iter().all(is_name_only_comp_target),
        Expr::Starred(s) => is_name_only_comp_target(&s.value),
        _ => false,
    }
}

pub(crate) fn is_safe_query_arguments(arguments: &Arguments) -> bool {
    arguments.args.len() + arguments.keywords.len() == 1
        && matches!(
            arguments.find_argument_value("expr", 0),
            Some(Expr::StringLiteral(s)) if !s.value.to_str().contains('@')
        )
}

fn is_non_callable_index_rhs(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::Slice(_)
        | Expr::BinOp(_)
        | Expr::UnaryOp(_)
        | Expr::Compare(_) => true,
        Expr::List(l) => l.elts.iter().all(is_non_callable_index_rhs),
        Expr::Tuple(t) => t.elts.iter().all(is_non_callable_index_rhs),
        _ => false,
    }
}

fn is_non_callable_slice_call(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    call: &ExprCall,
) -> bool {
    match call.func.as_ref() {
        Expr::Attribute(attr) => {
            !is_non_pandas_numpy_module(checker, &attr.value)
                && matches!(
                    attr.attr.as_str(),
                    "mean"
                        | "any"
                        | "all"
                        | "count"
                        | "isna"
                        | "isnull"
                        | "notna"
                        | "notnull"
                        | "isin"
                        | "between"
                        | "duplicated"
                        | "contains"
                        | "startswith"
                        | "endswith"
                        | "match"
                        | "fullmatch"
                        | "isnan"
                        | "isfinite"
                        | "isinf"
                )
                || (matches!(attr.attr.as_str(), "gt" | "ge" | "lt" | "le" | "eq" | "ne")
                    && is_pd_col_chain(checker, &attr.value))
        }
        Expr::Name(n) => {
            matches!(n.id.as_str(), "len" | "int" | "str" | "bool" | "slice")
                && is_unshadowed_builtin(checker, n, scope)
        }
        _ => false,
    }
}

fn is_provably_non_callable_slice<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::Slice(_)
        | Expr::BinOp(_)
        | Expr::UnaryOp(_)
        | Expr::Compare(_) => true,
        Expr::List(l) => l
            .elts
            .iter()
            .all(|e| is_provably_non_callable_slice(checker, scope, e)),
        Expr::Tuple(t) => t
            .elts
            .iter()
            .all(|e| is_provably_non_callable_slice(checker, scope, e)),
        Expr::Name(_) => {
            !is_ambiguous_global_star_binding(checker, expr)
                && !has_excessive_bindings(checker, expr)
                && checker.all_assignments_match(expr, is_non_callable_index_rhs)
        }
        Expr::If(if_e) => {
            is_provably_non_callable_slice(checker, scope, &if_e.body)
                && is_provably_non_callable_slice(checker, scope, &if_e.orelse)
        }
        Expr::BoolOp(b) => b
            .values
            .iter()
            .all(|v| is_provably_non_callable_slice(checker, scope, v)),
        Expr::Call(call) => is_non_callable_slice_call(checker, scope, call),
        _ => false,
    }
}

/// Returns `true` if a subscript slice could invoke a callable indexer (`df.loc[cb]`,
/// `df.loc[:, cb]`, `df[cb]`, `df.loc[flag and cb]`, `df.loc[cb if flag else 0]`, etc.).
pub(crate) fn slice_may_invoke_callable<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    !is_provably_non_callable_slice(checker, scope, expr)
}

fn is_non_generator_iterable_rhs(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    expr: &Expr,
) -> bool {
    match expr {
        Expr::List(_) | Expr::Tuple(_) | Expr::Set(_) | Expr::Dict(_) | Expr::StringLiteral(_) => {
            true
        }
        Expr::Call(call) => matches!(
            call.func.as_ref(),
            Expr::Name(n)
                if matches!(
                    n.id.as_str(),
                    "list" | "tuple" | "set" | "frozenset" | "dict" | "range"
                ) && is_unshadowed_builtin(checker, n, scope)
        ),
        _ => false,
    }
}

pub(crate) fn is_ambiguous_global_star_binding(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Name(name) = expr else {
        return false;
    };
    let semantic = checker.semantic();
    semantic
        .resolve_name(name)
        .is_some_and(|id| semantic.binding(id).scope == ScopeId::global())
        && semantic.scopes[ScopeId::global()].uses_star_imports()
}

fn has_excessive_bindings(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Name(name) = expr else {
        return false;
    };
    let semantic = checker.semantic();
    let Some(bid) = semantic.resolve_name(name) else {
        return false;
    };
    semantic.scopes[semantic.binding(bid).scope]
        .get_all(name.id.as_str())
        .nth(64)
        .is_some()
}

#[derive(Clone, Copy)]
enum KnownFrames<'a, 'b> {
    None,
    Set(&'b FxHashSet<&'a str>),
    Single(&'b str),
    Step {
        frame: &'b str,
        extra: Option<&'b str>,
        derived: &'b FxHashMap<&'a str, Rc<FrameCols<'a>>>,
        locals: &'b LocalFrameStore<'a>,
    },
    Tracked(TrackedNames<'a, 'b>),
}

impl KnownFrames<'_, '_> {
    fn contains(self, name: &str) -> bool {
        match self {
            Self::None => false,
            Self::Set(set) => set.contains(name),
            Self::Single(only) => only == name,
            Self::Step {
                frame,
                extra,
                derived,
                locals,
            } => {
                frame == name
                    || extra == Some(name)
                    || derived.contains_key(name)
                    || locals.is_dataframe(name)
            }
            Self::Tracked(tracked) => tracked.contains(name),
        }
    }
}

fn is_pandas_index_or_columns_attr(
    checker: &Checker<'_>,
    attr: &ruff_python_ast::ExprAttribute,
    known_frames: KnownFrames<'_, '_>,
    df_ctx: &mut DfProvenanceCtx,
) -> bool {
    if !matches!(attr.attr.as_str(), "index" | "columns") {
        return false;
    }
    if receiver_is_provably_dataframe_ctx(checker, &attr.value, known_frames, df_ctx)
        || chain_roots_at_pandas_constructor(checker, &attr.value)
    {
        return true;
    }
    if attr.attr.as_str() == "index" {
        if let Expr::Subscript(sub) = attr.value.as_ref()
            && sub.slice.is_string_literal_expr()
            && receiver_is_provably_dataframe_ctx(checker, &sub.value, known_frames, df_ctx)
        {
            return true;
        }
        if let Expr::Name(n) = attr.value.as_ref()
            && has_non_generator_param_annotation(checker, n, NonGenAnnMode::Strict)
        {
            return true;
        }
    }
    false
}

const MAX_NON_GEN_STEPS: usize = 512;
const MAX_NON_GEN_DF_STEPS: usize = 256;

type NonGenCacheKey = (BindingId, Option<ScopeId>, u8);

thread_local! {
    static NON_GEN_BINDING_CACHE: std::cell::RefCell<Option<FxHashMap<NonGenCacheKey, bool>>> =
        const { std::cell::RefCell::new(None) };
}

pub(crate) struct NonGenCacheGuard {
    prev: Option<FxHashMap<NonGenCacheKey, bool>>,
}

impl Drop for NonGenCacheGuard {
    fn drop(&mut self) {
        NON_GEN_BINDING_CACHE.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                *guard = self.prev.take();
            }
        });
    }
}

pub(crate) fn enter_non_gen_binding_cache() -> NonGenCacheGuard {
    let prev = NON_GEN_BINDING_CACHE.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut guard| guard.replace(FxHashMap::default()))
    });
    NonGenCacheGuard { prev }
}

fn non_gen_cache_get(key: NonGenCacheKey) -> Option<bool> {
    NON_GEN_BINDING_CACHE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(|map| map.get(&key).copied()))
    })
}

fn non_gen_cache_insert(key: NonGenCacheKey, value: bool) {
    NON_GEN_BINDING_CACHE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut()
            && let Some(map) = guard.as_mut()
        {
            map.insert(key, value);
        }
    });
}

struct NonGenCtx {
    remaining: std::cell::Cell<usize>,
    leaf_cache: std::cell::RefCell<FxHashMap<BindingId, bool>>,
    df_ctx: std::cell::RefCell<DfProvenanceCtx>,
}

impl NonGenCtx {
    fn new() -> Self {
        Self {
            remaining: std::cell::Cell::new(MAX_NON_GEN_STEPS),
            leaf_cache: std::cell::RefCell::new(FxHashMap::default()),
            df_ctx: std::cell::RefCell::new(DfProvenanceCtx {
                steps: MAX_PROVENANCE_STEPS.saturating_sub(MAX_NON_GEN_DF_STEPS),
                ..DfProvenanceCtx::default()
            }),
        }
    }

    fn tick(&self) -> bool {
        let rem = self.remaining.get();
        if rem == 0 {
            return false;
        }
        self.remaining.set(rem - 1);
        true
    }

    fn budget_exhausted(&self) -> bool {
        self.remaining.get() == 0 || self.df_ctx.borrow().steps >= MAX_PROVENANCE_STEPS
    }
}

pub(crate) fn is_non_generator_iterable<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    let ctx = NonGenCtx::new();
    is_non_generator_iterable_with_frames(checker, scope, expr, KnownFrames::None, &ctx)
}

fn is_non_generator_iterable_with_frames<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    known_frames: KnownFrames<'_, '_>,
    ctx: &NonGenCtx,
) -> bool {
    if !ctx.tick() {
        return false;
    }
    match expr {
        Expr::List(l) => !l.elts.iter().any(Expr::is_starred_expr),
        Expr::Tuple(t) => !t.elts.iter().any(Expr::is_starred_expr),
        Expr::Set(s) => !s.elts.iter().any(Expr::is_starred_expr),
        Expr::Dict(d) => d.items.iter().all(|item| item.key.is_some()),
        Expr::StringLiteral(_) => true,
        Expr::Attribute(attr) => is_pandas_index_or_columns_attr(
            checker,
            attr,
            known_frames,
            &mut ctx.df_ctx.borrow_mut(),
        ),
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Name(n) if is_unshadowed_builtin(checker, n, scope) => match n.id.as_str() {
                "range" => true,
                "list" | "tuple" | "set" | "frozenset" => {
                    call.arguments.keywords.is_empty()
                        && match call.arguments.args.as_slice() {
                            [] => true,
                            [arg] => is_non_generator_iterable_with_frames(
                                checker,
                                scope,
                                arg,
                                known_frames,
                                ctx,
                            ),
                            _ => false,
                        }
                }
                "dict" => {
                    call.arguments.args.is_empty()
                        && call.arguments.keywords.iter().all(|kw| kw.arg.is_some())
                }
                _ => false,
            },
            _ => false,
        },
        Expr::Name(n) => {
            let cache_key = checker
                .semantic()
                .resolve_name(n)
                .map(|id| (id, scope, 0u8));
            if let Some(key) = cache_key
                && let Some(cached) = non_gen_cache_get(key)
            {
                return cached;
            }
            let result = !is_ambiguous_global_star_binding(checker, expr)
                && !has_excessive_bindings(checker, expr)
                && checker.all_assignments_match(expr, |rhs| {
                    ctx.tick() && is_non_generator_iterable_rhs(checker, scope, rhs)
                });
            if let Some(key) = cache_key
                && (result || !ctx.budget_exhausted())
            {
                non_gen_cache_insert(key, result);
            }
            result
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum NonGenAnnMode {
    /// Only flat non-container-of-unknown types (`str`, `bytes`, `range`, `pd.Series`,
    /// `pd.DataFrame`, `pd.Index`, `np.ndarray`) — safe for `DataFrame(data=...)`.
    Strict,
    /// `Strict` plus non-mapping sequences/sets (`list`, `tuple`, `set`, `frozenset`,
    /// `Sequence`, `Collection`, `AbstractSet`) — safe for `isin(values=...)`.
    FlatSequence,
    /// `FlatSequence` plus mappings (`dict`, `Mapping`, `defaultdict`, `OrderedDict`) —
    /// safe for shallow key-iterating consumers (`index=`, `columns=`, `"".join(...)`).
    AnyCollection,
}

fn has_non_generator_param_annotation(
    checker: &Checker<'_>,
    name: &ExprName,
    mode: NonGenAnnMode,
) -> bool {
    let semantic = checker.semantic();
    let Some(binding) = semantic.resolve_name(name).map(|id| semantic.binding(id)) else {
        return false;
    };
    if binding.scope == ScopeId::global() && semantic.scopes[ScopeId::global()].uses_star_imports()
    {
        return false;
    }
    if checker.externally_rebound(binding.scope, name.id.as_str()) {
        return false;
    }
    let is_safe_ann = |ann: &Expr| {
        let base = map_subscript(ann);
        let Some(qn) = semantic.resolve_qualified_name(base) else {
            return false;
        };
        match qn.segments() {
            ["", "str" | "bytes" | "range"] => true,
            ["pandas", "Series" | "DataFrame" | "Index"] => {
                checker.resolves_unambiguously_to_module(base, "pandas")
            }
            ["numpy", "ndarray"] => checker.resolves_unambiguously_to_module(base, "numpy"),
            ["", "list" | "tuple" | "set" | "frozenset"]
            | [
                "typing" | "collections",
                "List" | "Tuple" | "Set" | "FrozenSet" | "Sequence" | "MutableSequence"
                | "AbstractSet" | "MutableSet",
            ]
            | [
                "collections",
                "abc",
                "Sequence" | "MutableSequence" | "Set" | "MutableSet",
            ] => matches!(
                mode,
                NonGenAnnMode::FlatSequence | NonGenAnnMode::AnyCollection
            ),
            ["", "dict"]
            | [
                "typing" | "collections",
                "Dict" | "Mapping" | "MutableMapping" | "OrderedDict" | "defaultdict"
                | "DefaultDict" | "Collection",
            ]
            | [
                "collections",
                "abc",
                "Mapping" | "MutableMapping" | "Collection",
            ] => {
                matches!(mode, NonGenAnnMode::AnyCollection)
            }
            _ => false,
        }
    };
    let mut saw_binding = false;
    for id in semantic.scopes[binding.scope].get_all(name.id.as_str()) {
        let b = semantic.binding(id);
        if matches!(b.kind, BindingKind::Annotation) {
            continue;
        }
        saw_binding = true;
        if semantic.rebinding_scopes(id).is_some() {
            return false;
        }
        let ok = match (&b.kind, b.statement(semantic)) {
            (BindingKind::Argument, Some(Stmt::FunctionDef(function))) => function
                .parameters
                .iter_non_variadic_params()
                .find(|param| param.identifier() == b.range)
                .and_then(|param| param.annotation())
                .is_some_and(is_safe_ann),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    saw_binding
}

pub(crate) fn is_scalar_literal_expr(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::UnaryOp(u) => {
            matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) && u.operand.is_number_literal_expr()
        }
        _ => false,
    }
}

fn is_non_generator_iterable_or_annotated<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    known_frames: KnownFrames<'_, '_>,
    ctx: &NonGenCtx,
) -> bool {
    is_non_generator_iterable_with_frames(checker, scope, expr, known_frames, ctx)
        || matches!(expr, Expr::Name(n) if has_non_generator_param_annotation(checker, n, NonGenAnnMode::AnyCollection))
}

fn is_inline_flat_non_dict_iterable<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    rhs: &'a Expr,
    ctx: &NonGenCtx,
) -> bool {
    if !ctx.tick() {
        return false;
    }
    match rhs {
        Expr::List(l) => !l.elts.iter().any(Expr::is_starred_expr),
        Expr::Tuple(t) => !t.elts.iter().any(Expr::is_starred_expr),
        Expr::Set(s) => !s.elts.iter().any(Expr::is_starred_expr),
        Expr::StringLiteral(_) => true,
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Name(n) if is_unshadowed_builtin(checker, n, scope) => match n.id.as_str() {
                "range" => true,
                "list" | "tuple" | "set" | "frozenset" => {
                    call.arguments.keywords.is_empty()
                        && match call.arguments.args.as_slice() {
                            [] => true,
                            [arg] => is_non_generator_iterable_rhs(checker, scope, arg),
                            _ => false,
                        }
                }
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

/// Non-recursive check for an assigned RHS whose result is already materialized as a flat
/// non-dict container (`list(...)`, `tuple(...)`, `set(...)`, `frozenset(...)`, `range(...)`, or
/// literal sequence). Never recurses into `all_assignments_match`, avoiding cubic chains on
/// `vals = list(vals)`.
fn is_materialized_flat_non_dict_rhs(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    rhs: &Expr,
    ctx: &NonGenCtx,
) -> bool {
    if !ctx.tick() {
        return false;
    }
    match rhs {
        Expr::List(l) => !l.elts.iter().any(Expr::is_starred_expr),
        Expr::Tuple(t) => !t.elts.iter().any(Expr::is_starred_expr),
        Expr::Set(s) => !s.elts.iter().any(Expr::is_starred_expr),
        Expr::StringLiteral(_) => true,
        Expr::Call(call) => matches!(
            call.func.as_ref(),
            Expr::Name(n)
                if matches!(n.id.as_str(), "list" | "tuple" | "set" | "frozenset" | "range")
                    && is_unshadowed_builtin(checker, n, scope)
        ),
        _ => false,
    }
}

pub(crate) fn is_sole_scope_binding(
    semantic: &SemanticModel<'_>,
    id: BindingId,
    name: &str,
) -> bool {
    let scope = &semantic.scopes[semantic.binding(id).scope];
    scope.get(name) == Some(id) && scope.shadowed_binding(id).is_none()
}

const MAX_PROVENANCE_STEPS: usize = 2_048;

#[derive(Default)]
struct DfProvenanceCtx {
    in_progress: FxHashSet<BindingId>,
    memo: FxHashMap<BindingId, bool>,
    steps: usize,
}

impl DfProvenanceCtx {
    fn tick(&mut self) -> bool {
        if self.steps >= MAX_PROVENANCE_STEPS {
            return false;
        }
        self.steps += 1;
        true
    }
}

fn expr_references_frame_column(expr: &Expr, frame_name: &str) -> bool {
    struct FrameColFinder<'a> {
        frame_name: &'a str,
        found: bool,
    }
    impl<'a> Visitor<'a> for FrameColFinder<'_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            match expr {
                Expr::Subscript(sub)
                    if sub.slice.is_string_literal_expr()
                        && loose_chain_root_name(&sub.value) == Some(self.frame_name) =>
                {
                    self.found = true;
                    return;
                }
                _ => {}
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = FrameColFinder {
        frame_name,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

pub(crate) fn is_strict_boolean_mask_for_frame(
    checker: &Checker<'_>,
    expr: &Expr,
    frame_name: &str,
) -> bool {
    let mut ctx = DfProvenanceCtx::default();
    expr_references_frame_column(expr, frame_name)
        && is_strict_boolean_mask_ctx(checker, expr, Some(frame_name), KnownFrames::None, &mut ctx)
}

fn is_direct_frame_expr(
    checker: &Checker<'_>,
    expr: &Expr,
    frame_root: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    if frame_root.is_some_and(|r| is_name(expr, r)) {
        return true;
    }
    match classify_dataframe_chain_ctx(checker, expr, frame_root, known_frames, ctx) {
        ChainProvenance::Proven | ChainProvenance::SelfRef => true,
        ChainProvenance::RootName(n) => {
            frame_root == Some(n.id.as_str())
                || name_is_provably_dataframe_ctx(checker, n, known_frames, ctx)
        }
        ChainProvenance::Invalid => false,
    }
}

fn is_pandas_dt_vector_attr(name: &str) -> bool {
    matches!(
        name,
        "year"
            | "month"
            | "day"
            | "hour"
            | "minute"
            | "second"
            | "microsecond"
            | "nanosecond"
            | "date"
            | "time"
            | "dayofweek"
            | "day_of_week"
            | "weekday"
            | "dayofyear"
            | "day_of_year"
            | "quarter"
            | "days"
            | "is_month_start"
            | "is_month_end"
            | "is_quarter_start"
            | "is_quarter_end"
            | "is_year_start"
            | "is_year_end"
            | "is_leap_year"
    )
}

fn is_vector_operand_expr(
    checker: &Checker<'_>,
    expr: &Expr,
    frame_root: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    let mut stack: Vec<&Expr> = vec![expr];
    while let Some(cur) = stack.pop() {
        if !ctx.tick() {
            return false;
        }
        match cur {
            Expr::Subscript(sub) => {
                if sub.slice.is_string_literal_expr()
                    && is_direct_frame_expr(checker, &sub.value, frame_root, known_frames, ctx)
                {
                    return true;
                }
            }
            Expr::Attribute(attr) => {
                let name = attr.attr.as_str();
                if name == "index"
                    && is_direct_frame_expr(checker, &attr.value, frame_root, known_frames, ctx)
                {
                    return true;
                }
                if matches!(name, "values" | "array") {
                    stack.push(&attr.value);
                } else if name == "codes"
                    && let Expr::Attribute(inner) = attr.value.as_ref()
                    && inner.attr.as_str() == "cat"
                {
                    stack.push(&inner.value);
                } else if is_pandas_dt_vector_attr(name)
                    && let Expr::Attribute(inner) = attr.value.as_ref()
                {
                    if inner.attr.as_str() == "index"
                        && is_direct_frame_expr(
                            checker,
                            &inner.value,
                            frame_root,
                            known_frames,
                            ctx,
                        )
                    {
                        return true;
                    }
                    if inner.attr.as_str() == "dt" {
                        stack.push(&inner.value);
                    }
                }
            }
            Expr::BinOp(b) if b.op != Operator::MatMult => {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            Expr::UnaryOp(u) if u.op != UnaryOp::Not => {
                stack.push(&u.operand);
            }
            Expr::Call(call) => {
                if is_pandas_function(checker, &call.func, "col") {
                    return true;
                }
                if let Expr::Attribute(attr) = call.func.as_ref() {
                    match attr.attr.as_str() {
                        "abs" | "round" | "clip" | "fillna" | "astype" | "shift" | "diff"
                        | "pct_change" | "cumsum" | "cumprod" | "cummin" | "cummax" => {
                            stack.push(&attr.value);
                        }
                        "len" | "lower" | "upper" | "strip" | "lstrip" | "rstrip" => {
                            if let Expr::Attribute(inner) = attr.value.as_ref()
                                && inner.attr.as_str() == "str"
                            {
                                stack.push(&inner.value);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Strict boolean-mask check requiring positive vector provenance (rejecting scalar comparisons
/// like `len(cfg) > 0`, `s.sum() > 0`, `df["s"].is_unique == True`, `df.index.nlevels > 0`,
/// `1 == 1`, `code == 1`, identity/membership tests, bitwise integer arithmetic, bare non-`.str`
/// string methods, and bitwise-inverted integer literals).
fn is_strict_boolean_mask(
    checker: &Checker<'_>,
    expr: &Expr,
    frame_root: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    let mut ctx = DfProvenanceCtx::default();
    is_strict_boolean_mask_ctx(checker, expr, frame_root, known_frames, &mut ctx)
}

fn is_strict_boolean_mask_ctx(
    checker: &Checker<'_>,
    expr: &Expr,
    frame_root: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    let mut stack: Vec<&Expr> = vec![expr];
    while let Some(cur) = stack.pop() {
        if !ctx.tick() {
            return false;
        }
        match cur {
            Expr::BinOp(binary)
                if matches!(
                    binary.op,
                    Operator::BitAnd | Operator::BitOr | Operator::BitXor
                ) =>
            {
                stack.push(&binary.right);
                stack.push(&binary.left);
            }
            Expr::UnaryOp(unary) if unary.op == UnaryOp::Invert => {
                stack.push(&unary.operand);
            }
            Expr::Compare(cmp) => {
                let ok = cmp.ops.len() == 1
                    && matches!(
                        cmp.ops[0],
                        CmpOp::Eq | CmpOp::NotEq | CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE
                    )
                    && cmp.operands.iter().any(|op| {
                        is_vector_operand_expr(checker, op, frame_root, known_frames, ctx)
                    });
                if !ok {
                    return false;
                }
            }
            Expr::Call(call) => {
                let ok = match call.func.as_ref() {
                    Expr::Attribute(attr) => match attr.attr.as_str() {
                        "isin" | "isna" | "isnull" | "notna" | "notnull" | "between"
                        | "duplicated" => {
                            is_pd_col_chain(checker, &attr.value)
                                || is_vector_operand_expr(
                                    checker,
                                    &attr.value,
                                    frame_root,
                                    known_frames,
                                    ctx,
                                )
                                || is_direct_frame_expr(
                                    checker,
                                    &attr.value,
                                    frame_root,
                                    known_frames,
                                    ctx,
                                )
                        }
                        "gt" | "ge" | "lt" | "le" | "eq" | "ne" => {
                            is_pd_col_chain(checker, &attr.value)
                        }
                        "contains" | "startswith" | "endswith" | "match" | "fullmatch" => matches!(
                            attr.value.as_ref(),
                            Expr::Attribute(inner)
                                if inner.attr.as_str() == "str"
                                    && is_vector_operand_expr(
                                        checker,
                                        &inner.value,
                                        frame_root,
                                        known_frames,
                                        ctx,
                                    )
                        ),
                        _ => false,
                    },
                    _ => false,
                };
                if !ok {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn is_row_filter_subscript(
    checker: &Checker<'_>,
    sub: &ExprSubscript,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    let mut ctx = DfProvenanceCtx::default();
    is_row_filter_subscript_ctx(checker, sub, known_frames, &mut ctx)
}

fn is_row_filter_subscript_ctx(
    checker: &Checker<'_>,
    sub: &ExprSubscript,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    if sub.slice.is_slice_expr() {
        return true;
    }
    let frame_root = match sub.value.as_ref() {
        Expr::Attribute(attr) if attr.attr.as_str() == "loc" => loose_chain_root_name(&attr.value),
        other => loose_chain_root_name(other),
    };
    is_strict_boolean_mask_ctx(checker, &sub.slice, frame_root, known_frames, ctx)
        || matches!(
            sub.slice.as_ref(),
            Expr::Tuple(t)
                if matches!(
                    t.elts.as_slice(),
                    [row_sel, Expr::Slice(col_slice)]
                        if (is_strict_boolean_mask_ctx(
                            checker,
                            row_sel,
                            frame_root,
                            known_frames,
                            ctx,
                        ) || row_sel.is_slice_expr())
                            && col_slice.lower.is_none()
                            && col_slice.upper.is_none()
                            && col_slice.step.is_none()
                )
        )
}

fn is_column_loc_slice_ctx(
    checker: &Checker<'_>,
    sub: &ExprSubscript,
    frame_root: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
    df_ctx: &mut DfProvenanceCtx,
) -> bool {
    matches!(
        sub.slice.as_ref(),
        Expr::Tuple(t)
            if matches!(
                t.elts.as_slice(),
                [rows, cols]
                    if (rows.is_slice_expr()
                        || is_strict_boolean_mask_ctx(checker, rows, frame_root, known_frames, df_ctx))
                        && (cols.is_string_literal_expr()
                            || cols.is_number_literal_expr()
                            || matches!(
                                cols,
                                Expr::List(l)
                                    if l.elts.iter().all(|e| {
                                        e.is_string_literal_expr() || e.is_number_literal_expr()
                                    })
                            ))
            )
    )
}

fn is_column_loc_slice(
    checker: &Checker<'_>,
    sub: &ExprSubscript,
    frame_root: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    let mut df_ctx = DfProvenanceCtx::default();
    is_column_loc_slice_ctx(checker, sub, frame_root, known_frames, &mut df_ctx)
}

fn is_column_loc_subscript_ctx(
    checker: &Checker<'_>,
    sub: &ExprSubscript,
    known_frames: KnownFrames<'_, '_>,
    df_ctx: &mut DfProvenanceCtx,
) -> bool {
    let Expr::Attribute(attr) = sub.value.as_ref() else {
        return false;
    };
    matches!(attr.attr.as_str(), "loc" | "iloc")
        && receiver_is_provably_dataframe_ctx(checker, &attr.value, known_frames, df_ctx)
        && is_column_loc_slice_ctx(
            checker,
            sub,
            loose_chain_root_name(&attr.value),
            known_frames,
            df_ctx,
        )
}

fn is_non_dict_binop(expr: &Expr) -> bool {
    matches!(expr, Expr::BinOp(b) if b.op != Operator::BitOr) || matches!(expr, Expr::UnaryOp(_))
}

/// Strictly non-recursive leaf check (never calls `all_assignments_match`), preventing stack
/// overflows on cyclic assignments (`d = {"ids": d["ids"]}`) and cubic scaling on long chains.
fn is_directly_non_generator_leaf<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    ctx: &NonGenCtx,
) -> bool {
    if is_scalar_literal_expr(expr) || is_non_dict_binop(expr) {
        return true;
    }
    if !ctx.tick() {
        return false;
    }
    if matches!(
        expr,
        Expr::Subscript(sub)
            if is_column_loc_subscript_ctx(
                checker,
                sub,
                KnownFrames::None,
                &mut ctx.df_ctx.borrow_mut(),
            )
    ) || is_inline_flat_non_dict_iterable(checker, scope, expr, ctx)
    {
        return true;
    }
    if let Expr::Name(n) = expr {
        if has_non_generator_param_annotation(checker, n, NonGenAnnMode::FlatSequence) {
            return true;
        }
        // Single-binding immutable/flat local (`vals = [1, 2]`), memoized in `ctx.leaf_cache`.
        let semantic = checker.semantic();
        if let Some(id) = semantic.resolve_name(n) {
            if let Some(&cached) = ctx.leaf_cache.borrow().get(&id) {
                return cached;
            }
            let binding = semantic.binding(id);
            let result = (binding.scope != ScopeId::global()
                || !semantic.scopes[ScopeId::global()].uses_star_imports())
                && is_sole_scope_binding(semantic, id, n.id.as_str())
                && !checker.externally_rebound(binding.scope, n.id.as_str())
                && semantic.rebinding_scopes(id).is_none()
                && matches!(
                    binding.statement(semantic),
                    Some(Stmt::Assign(assign))
                        if matches!(assign.targets.as_slice(), [Expr::Name(target)] if target.id == n.id)
                            && (is_scalar_literal_expr(&assign.value)
                                || is_non_dict_binop(&assign.value)
                                || is_materialized_flat_non_dict_rhs(checker, scope, &assign.value, ctx))
                );
            if result || !ctx.budget_exhausted() {
                ctx.leaf_cache.borrow_mut().insert(id, result);
            }
            return result;
        }
    }
    false
}

fn dict_key_is_non_generator_leaf<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    dict: &'a ruff_python_ast::ExprDict,
    key: &str,
    ctx: &NonGenCtx,
) -> bool {
    let mut found = false;
    for item in &dict.items {
        if !ctx.tick() {
            return false;
        }
        let Some(Expr::StringLiteral(k)) = item.key.as_ref() else {
            return false;
        };
        if k.value.to_str() == key {
            found = true;
            if !is_directly_non_generator_leaf(checker, scope, &item.value, ctx) {
                return false;
            }
        }
    }
    found
}

fn dict_call_key_is_non_generator_leaf<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    call: &'a ExprCall,
    key: &str,
    ctx: &NonGenCtx,
) -> bool {
    if !matches!(call.func.as_ref(), Expr::Name(n) if n.id.as_str() == "dict" && is_unshadowed_builtin(checker, n, scope))
        || !call.arguments.args.is_empty()
    {
        return false;
    }
    let mut found = false;
    for kw in &call.arguments.keywords {
        if !ctx.tick() {
            return false;
        }
        let Some(arg) = &kw.arg else {
            return false;
        };
        if arg.as_str() == key {
            found = true;
            if !is_directly_non_generator_leaf(checker, scope, &kw.value, ctx) {
                return false;
            }
        }
    }
    found
}

fn is_dataframe_only_reader(name: &str) -> bool {
    matches!(
        name,
        "read_csv"
            | "read_parquet"
            | "read_feather"
            | "read_fwf"
            | "read_orc"
            | "read_sas"
            | "read_spss"
            | "read_sql"
            | "read_sql_query"
            | "read_sql_table"
            | "read_stata"
            | "read_table"
            | "read_xml"
    )
}

fn is_pandas_read_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !lists_every_argument(&call.arguments) {
        return false;
    }
    if call.arguments.keywords.iter().any(|kw| {
        kw.arg
            .as_deref()
            .is_some_and(|k| matches!(k, "chunksize" | "iterator"))
    }) {
        return false;
    }
    match call.func.as_ref() {
        Expr::Attribute(attr) => {
            is_dataframe_only_reader(attr.attr.as_str())
                && is_module_name(checker, &attr.value)
                && checker.resolves_unambiguously_to_module(&attr.value, "pandas")
        }
        Expr::Name(_) => checker
            .semantic()
            .resolve_qualified_name(&call.func)
            .is_some_and(
                |qn| matches!(qn.segments(), ["pandas", name] if is_dataframe_only_reader(name)),
            )
            && checker.resolves_unambiguously_to_module(&call.func, "pandas"),
        _ => false,
    }
}

fn is_dataframe_annotation(checker: &Checker<'_>, ann: &Expr) -> bool {
    let base = map_subscript(ann);
    checker
        .semantic()
        .resolve_qualified_name(base)
        .is_some_and(|qn| matches!(qn.segments(), ["pandas", "DataFrame"]))
        && checker.resolves_unambiguously_to_module(base, "pandas")
}

fn binding_has_dataframe_param_annotation(checker: &Checker<'_>, binding: &Binding<'_>) -> bool {
    let semantic = checker.semantic();
    matches!(
        (&binding.kind, binding.statement(semantic)),
        (BindingKind::Argument, Some(Stmt::FunctionDef(function)))
            if function
                .parameters
                .iter_non_variadic_params()
                .find(|param| param.identifier() == binding.range)
                .and_then(|param| param.annotation())
                .is_some_and(|ann| is_dataframe_annotation(checker, ann))
    )
}

fn binding_is_unannotated_param(checker: &Checker<'_>, binding: &Binding<'_>) -> bool {
    let semantic = checker.semantic();
    matches!(
        (&binding.kind, binding.statement(semantic)),
        (BindingKind::Argument, Some(Stmt::FunctionDef(function)))
            if function
                .parameters
                .iter_non_variadic_params()
                .find(|param| param.identifier() == binding.range)
                .is_some_and(|param| param.annotation().is_none())
    )
}

enum ChainProvenance<'a> {
    Proven,
    SelfRef,
    RootName(&'a ExprName),
    Invalid,
}

/// Strictly validates that every outer link in `expr` preserves a pandas `DataFrame` (rejecting
/// arbitrary `.pipe`, `.agg`, `.to_dict`, `.attrs`, and unknown calls) and returns the root
/// provenance so callers can verify the receiver is genuinely a `DataFrame`.
fn classify_dataframe_chain_ctx<'a>(
    checker: &Checker<'_>,
    expr: &'a Expr,
    self_name: Option<&str>,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> ChainProvenance<'a> {
    let mut cursor = expr;
    let mut saw_link = false;
    loop {
        match cursor {
            Expr::Call(call) => {
                if is_pandas_function(checker, &call.func, "DataFrame")
                    || is_pandas_function(checker, &call.func, "merge")
                    || is_pandas_read_call(checker, call)
                {
                    return ChainProvenance::Proven;
                }
                let Expr::Attribute(attr) = call.func.as_ref() else {
                    return ChainProvenance::Invalid;
                };
                if attr.value.is_string_literal_expr() {
                    return ChainProvenance::Invalid;
                }
                match attr.attr.as_str() {
                    "dropna" | "fillna" | "assign" | "query" | "merge" | "join" | "sort_values"
                    | "sort_index" | "reset_index" | "drop_duplicates" | "head" | "tail"
                    | "pivot" | "pivot_table" | "melt" | "copy" | "astype" => {
                        saw_link = true;
                        cursor = &attr.value;
                    }
                    "sum" | "mean" | "min" | "max" | "count" | "median" | "std" | "var"
                    | "first" | "last" => {
                        let Expr::Call(inner) = attr.value.as_ref() else {
                            return ChainProvenance::Invalid;
                        };
                        let Expr::Attribute(gb) = inner.func.as_ref() else {
                            return ChainProvenance::Invalid;
                        };
                        if gb.attr.as_str() != "groupby"
                            || is_non_pandas_numpy_module(checker, &gb.value)
                        {
                            return ChainProvenance::Invalid;
                        }
                        saw_link = true;
                        cursor = &gb.value;
                    }
                    _ => return ChainProvenance::Invalid,
                }
            }
            Expr::Subscript(sub)
                if is_row_filter_subscript_ctx(checker, sub, known_frames, ctx) =>
            {
                saw_link = true;
                cursor = match sub.value.as_ref() {
                    Expr::Attribute(attr) if attr.attr.as_str() == "loc" => &attr.value,
                    other => other,
                };
            }
            Expr::Name(n) => {
                if saw_link && self_name == Some(n.id.as_str()) {
                    return ChainProvenance::SelfRef;
                }
                return ChainProvenance::RootName(n);
            }
            _ => return ChainProvenance::Invalid,
        }
    }
}

/// Cycle-safe, memoized check that `start` resolves to a provably pandas `DataFrame` (via
/// `pd.DataFrame` annotation, `pd.read_*`/`DataFrame`/`merge`, DataFrame-preserving method chains,
/// or mask-indexed frame set), rejecting `Series`, unannotated parameters, and dicts.
fn name_is_provably_dataframe_ctx(
    checker: &Checker<'_>,
    start: &ExprName,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(start) else {
        return false;
    };
    if let Some(&cached) = ctx.memo.get(&id) {
        return cached;
    }
    if ctx.in_progress.len() >= 32 || !ctx.in_progress.insert(id) {
        return false;
    }
    let result = compute_name_is_provably_dataframe(checker, start, id, known_frames, ctx);
    ctx.in_progress.remove(&id);
    ctx.memo.insert(id, result);
    result
}

fn compute_name_is_provably_dataframe(
    checker: &Checker<'_>,
    current: &ExprName,
    id: BindingId,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    let semantic = checker.semantic();
    let binding = semantic.binding(id);
    if binding.scope == ScopeId::global() && semantic.scopes[ScopeId::global()].uses_star_imports()
    {
        return false;
    }
    if checker.externally_rebound(binding.scope, current.id.as_str()) {
        return false;
    }
    if is_sole_scope_binding(semantic, id, current.id.as_str())
        && semantic.rebinding_scopes(id).is_none()
        && !typing::is_dict(binding, semantic)
        && !is_mapping(checker, binding)
        && known_frames.contains(current.id.as_str())
        && (binding_is_unannotated_param(checker, binding)
            || binding_has_dataframe_param_annotation(checker, binding))
    {
        return true;
    }
    let mut binding_ids = [None; 8];
    let mut count = 0usize;
    for bid in semantic.scopes[binding.scope].get_all(current.id.as_str()) {
        let b = semantic.binding(bid);
        if matches!(b.kind, BindingKind::Annotation) {
            continue;
        }
        if count == binding_ids.len() {
            return false;
        }
        binding_ids[count] = Some(bid);
        count += 1;
    }
    if count == 0 {
        return false;
    }
    if count == 1
        && let Some(only_id) = binding_ids[0]
        && let b = semantic.binding(only_id)
        && semantic.rebinding_scopes(only_id).is_none()
        && !typing::is_dict(b, semantic)
        && !is_mapping(checker, b)
        && let Some(rhs) = binding_single_name_rhs(b, semantic, current.id.as_str())
    {
        return match classify_dataframe_chain_ctx(checker, rhs, None, known_frames, ctx) {
            ChainProvenance::Proven => true,
            ChainProvenance::RootName(next) => {
                name_is_provably_dataframe_ctx(checker, next, known_frames, ctx)
            }
            ChainProvenance::SelfRef | ChainProvenance::Invalid => false,
        };
    }
    let mut saw_proven_origin = false;
    for &bid in binding_ids[..count].iter().flatten() {
        let b = semantic.binding(bid);
        if semantic.rebinding_scopes(bid).is_some()
            || typing::is_dict(b, semantic)
            || is_mapping(checker, b)
        {
            return false;
        }
        if binding_has_dataframe_param_annotation(checker, b) {
            saw_proven_origin = true;
            continue;
        }
        let Some(rhs) = binding_single_name_rhs(b, semantic, current.id.as_str()) else {
            return false;
        };
        match classify_dataframe_chain_ctx(
            checker,
            rhs,
            Some(current.id.as_str()),
            known_frames,
            ctx,
        ) {
            ChainProvenance::Proven => saw_proven_origin = true,
            ChainProvenance::SelfRef => {}
            ChainProvenance::RootName(root)
                if known_frames.contains(root.id.as_str())
                    && semantic.resolve_name(root).is_some_and(|rid| {
                        let rb = semantic.binding(rid);
                        is_sole_scope_binding(semantic, rid, root.id.as_str())
                            && semantic.rebinding_scopes(rid).is_none()
                            && (binding_is_unannotated_param(checker, rb)
                                || binding_has_dataframe_param_annotation(checker, rb))
                    }) =>
            {
                saw_proven_origin = true;
            }
            ChainProvenance::RootName(root)
                if semantic.resolve_name(root).is_some_and(|rid| {
                    is_sole_scope_binding(semantic, rid, root.id.as_str())
                        && binding_has_dataframe_param_annotation(checker, semantic.binding(rid))
                }) =>
            {
                saw_proven_origin = true;
            }
            _ => return false,
        }
    }
    saw_proven_origin
}

fn binding_single_name_rhs<'a>(
    binding: &Binding<'a>,
    semantic: &SemanticModel<'a>,
    name: &str,
) -> Option<&'a Expr> {
    match (&binding.kind, binding.statement(semantic)) {
        (BindingKind::Assignment, Some(Stmt::Assign(assign))) => {
            let [Expr::Name(target)] = assign.targets.as_slice() else {
                return None;
            };
            (target.id.as_str() == name).then_some(assign.value.as_ref())
        }
        (BindingKind::Assignment, Some(Stmt::AnnAssign(ann))) => {
            if !matches!(ann.target.as_ref(), Expr::Name(t) if t.id.as_str() == name) {
                return None;
            }
            ann.value.as_deref()
        }
        _ => None,
    }
}

fn is_non_generator_subscript<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    sub: &'a ExprSubscript,
    known_frames: KnownFrames<'_, '_>,
    ctx: &NonGenCtx,
) -> bool {
    if is_column_loc_subscript_ctx(checker, sub, known_frames, &mut ctx.df_ctx.borrow_mut()) {
        return true;
    }
    let Expr::StringLiteral(key) = sub.slice.as_ref() else {
        return false;
    };
    let key_str = key.value.to_str();
    match sub.value.as_ref() {
        Expr::Dict(d) => dict_key_is_non_generator_leaf(checker, scope, d, key_str, ctx),
        Expr::Call(c) => dict_call_key_is_non_generator_leaf(checker, scope, c, key_str, ctx),
        Expr::Name(n) => {
            name_is_provably_dataframe_ctx(checker, n, known_frames, &mut ctx.df_ctx.borrow_mut())
        }
        Expr::Subscript(inner)
            if is_row_filter_subscript_ctx(
                checker,
                inner,
                known_frames,
                &mut ctx.df_ctx.borrow_mut(),
            ) =>
        {
            matches!(
                inner.value.as_ref(),
                Expr::Name(n)
                    if name_is_provably_dataframe_ctx(
                        checker,
                        n,
                        known_frames,
                        &mut ctx.df_ctx.borrow_mut(),
                    )
            )
        }
        _ => false,
    }
}

fn is_non_generator_data_arg<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    known_frames: KnownFrames<'_, '_>,
    ctx: &NonGenCtx,
) -> bool {
    if is_scalar_literal_expr(expr) || is_non_dict_binop(expr) {
        return true;
    }
    if !ctx.tick() {
        return false;
    }
    if matches!(expr, Expr::Subscript(sub) if is_non_generator_subscript(checker, scope, sub, known_frames, ctx))
        || is_inline_flat_non_dict_iterable(checker, scope, expr, ctx)
        || matches!(
            expr,
            Expr::Attribute(attr)
                if is_pandas_index_or_columns_attr(
                    checker,
                    attr,
                    known_frames,
                    &mut ctx.df_ctx.borrow_mut(),
                )
        )
        || matches!(expr, Expr::Name(n) if has_non_generator_param_annotation(checker, n, NonGenAnnMode::FlatSequence))
    {
        return true;
    }
    if expr.is_name_expr()
        && !is_ambiguous_global_star_binding(checker, expr)
        && !has_excessive_bindings(checker, expr)
    {
        return checker.all_assignments_match(expr, |rhs| {
            ctx.tick()
                && (is_scalar_literal_expr(rhs)
                    || is_non_dict_binop(rhs)
                    || is_materialized_flat_non_dict_rhs(checker, scope, rhs, ctx)
                    || matches!(
                        rhs,
                        Expr::Subscript(sub) if is_non_generator_subscript(checker, scope, sub, known_frames, ctx)
                    ))
        });
    }
    false
}

fn is_non_generator_nested_container<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    mut check_elem: impl FnMut(&'a Expr) -> bool,
) -> Option<bool> {
    match expr {
        Expr::Dict(d) => Some(
            d.items
                .iter()
                .all(|item| item.key.is_some() && check_elem(&item.value)),
        ),
        Expr::List(l) => Some(
            l.elts
                .iter()
                .all(|elt| !elt.is_starred_expr() && check_elem(elt)),
        ),
        Expr::Tuple(t) => Some(
            t.elts
                .iter()
                .all(|elt| !elt.is_starred_expr() && check_elem(elt)),
        ),
        Expr::Set(s) => Some(
            s.elts
                .iter()
                .all(|elt| !elt.is_starred_expr() && check_elem(elt)),
        ),
        Expr::Call(call)
            if matches!(
                call.func.as_ref(),
                Expr::Name(n) if n.id.as_str() == "dict" && is_unshadowed_builtin(checker, n, scope)
            ) =>
        {
            Some(
                call.arguments.args.is_empty()
                    && call
                        .arguments
                        .keywords
                        .iter()
                        .all(|kw| kw.arg.is_some() && check_elem(&kw.value)),
            )
        }
        _ => None,
    }
}

fn is_non_generator_nested_data_arg<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    mode: NonGenAnnMode,
    known_frames: KnownFrames<'_, '_>,
    ctx: &NonGenCtx,
) -> bool {
    if !ctx.tick() {
        return false;
    }
    if let Some(ok) = is_non_generator_nested_container(checker, scope, expr, |e| {
        is_non_generator_data_arg(checker, scope, e, known_frames, ctx)
    }) {
        return ok;
    }
    if let Expr::Name(n) = expr {
        let mode_tag = match mode {
            NonGenAnnMode::Strict => 1u8,
            NonGenAnnMode::FlatSequence => 2u8,
            NonGenAnnMode::AnyCollection => 3u8,
        };
        let cache_key = checker
            .semantic()
            .resolve_name(n)
            .map(|id| (id, scope, mode_tag));
        if let Some(key) = cache_key
            && let Some(cached) = non_gen_cache_get(key)
        {
            return cached;
        }
        let result = if has_non_generator_param_annotation(checker, n, mode) {
            true
        } else if is_ambiguous_global_star_binding(checker, expr)
            || has_excessive_bindings(checker, expr)
        {
            false
        } else {
            checker.all_assignments_match(expr, |rhs| {
                if !ctx.tick() {
                    return false;
                }
                match rhs {
                    Expr::Tuple(t) => t.elts.iter().all(|elt| {
                        !elt.is_starred_expr()
                            && match mode {
                                NonGenAnnMode::Strict => is_scalar_literal_expr(elt),
                                _ => is_directly_non_generator_leaf(checker, scope, elt, ctx),
                            }
                    }),
                    _ if matches!(mode, NonGenAnnMode::FlatSequence)
                        && is_materialized_flat_non_dict_rhs(checker, scope, rhs, ctx) =>
                    {
                        true
                    }
                    _ if matches!(mode, NonGenAnnMode::Strict) => is_scalar_literal_expr(rhs),
                    _ => is_scalar_literal_expr(rhs) || is_non_dict_binop(rhs),
                }
            })
        };
        if let Some(key) = cache_key
            && (result || !ctx.budget_exhausted())
        {
            non_gen_cache_insert(key, result);
        }
        return result;
    }
    if matches!(mode, NonGenAnnMode::Strict) {
        return is_scalar_literal_expr(expr)
            || matches!(
                expr,
                Expr::Subscript(sub)
                    if is_column_loc_subscript_ctx(
                        checker,
                        sub,
                        known_frames,
                        &mut ctx.df_ctx.borrow_mut(),
                    ) || (sub.slice.is_string_literal_expr()
                        && matches!(
                            sub.value.as_ref(),
                            Expr::Name(n)
                                if name_is_provably_dataframe_ctx(
                                    checker,
                                    n,
                                    known_frames,
                                    &mut ctx.df_ctx.borrow_mut(),
                                )
                        ))
            );
    }
    is_non_generator_data_arg(checker, scope, expr, known_frames, ctx)
}

/// Returns `true` if a consuming library method or constructor (`isin`, `str.join`, `Series`,
/// `DataFrame` — both attribute and direct-import forms) receives an iterable argument that is not
/// provably a non-generator value or collection (covering positional and keyword forms including
/// `index`/`columns` and `DataFrame`/`isin` dict/list values).
pub(crate) fn call_consumes_unproven_iterable_with_frames<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    call: &'a ExprCall,
    known_frames: Option<&FxHashSet<&str>>,
) -> bool {
    call_consumes_unproven_iterable_known(
        checker,
        scope,
        call,
        known_frames.map_or(KnownFrames::None, KnownFrames::Set),
    )
}

fn call_consumes_unproven_iterable_known<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    call: &'a ExprCall,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    let bad_iter = |arg: Option<&'a Expr>| {
        arg.is_some_and(|e| {
            let ctx = NonGenCtx::new();
            !is_non_generator_iterable_or_annotated(checker, scope, e, known_frames, &ctx)
        })
    };
    let bad_data = |arg: Option<&'a Expr>| {
        arg.is_some_and(|e| {
            let ctx = NonGenCtx::new();
            !is_non_generator_data_arg(checker, scope, e, known_frames, &ctx)
        })
    };
    let bad_df_data = |arg: Option<&'a Expr>| {
        arg.is_some_and(|e| {
            let ctx = NonGenCtx::new();
            !is_non_generator_nested_data_arg(
                checker,
                scope,
                e,
                NonGenAnnMode::Strict,
                known_frames,
                &ctx,
            )
        })
    };
    let bad_isin_data = |arg: Option<&'a Expr>| {
        arg.is_some_and(|e| {
            let ctx = NonGenCtx::new();
            !is_non_generator_nested_data_arg(
                checker,
                scope,
                e,
                NonGenAnnMode::FlatSequence,
                known_frames,
                &ctx,
            )
        })
    };
    if is_pandas_function(checker, &call.func, "Series") {
        return bad_data(call.arguments.find_argument_value("data", 0))
            || bad_iter(call.arguments.find_argument_value("index", 1));
    }
    if is_pandas_function(checker, &call.func, "DataFrame") {
        return bad_df_data(call.arguments.find_argument_value("data", 0))
            || bad_iter(call.arguments.find_argument_value("index", 1))
            || bad_iter(call.arguments.find_argument_value("columns", 2));
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    match attr.attr.as_str() {
        "isin" => bad_isin_data(call.arguments.find_argument_value("values", 0)),
        "join" => attr.value.is_string_literal_expr() && bad_iter(call.arguments.args.first()),
        _ => false,
    }
}

/// Returns `true` for unshadowed builtin calls that cannot execute a deferred generator or
/// arbitrary callback (rejects `list(gen)`, `sum(gen)`, `sorted(xs, key=fn)`, etc.).
pub(crate) fn is_safe_builtin_call<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    name: &'a ExprName,
    arguments: &'a Arguments,
) -> bool {
    if !lists_every_argument(arguments) || !is_unshadowed_builtin(checker, name, scope) {
        return false;
    }
    match name.id.as_str() {
        "len" | "abs" | "round" | "int" | "float" | "bool" | "str" | "range" | "isinstance"
        | "issubclass" => true,
        "type" => arguments.args.len() == 1 && arguments.keywords.is_empty(),
        "min" | "max" => {
            if arguments
                .find_keyword("key")
                .is_some_and(|kw| !kw.value.is_none_literal_expr())
            {
                return false;
            }
            arguments.args.len() >= 2
                || arguments
                    .args
                    .first()
                    .is_some_and(|a| is_non_generator_iterable(checker, scope, a))
        }
        "sorted" => {
            arguments
                .find_keyword("key")
                .is_none_or(|kw| kw.value.is_none_literal_expr())
                && arguments
                    .args
                    .first()
                    .is_some_and(|a| is_non_generator_iterable(checker, scope, a))
        }
        "sum" | "any" | "all" | "reversed" | "enumerate" => arguments
            .args
            .first()
            .is_some_and(|a| is_non_generator_iterable(checker, scope, a)),
        "zip" => arguments
            .args
            .iter()
            .all(|a| is_non_generator_iterable(checker, scope, a)),
        "list" | "tuple" | "set" | "frozenset" => {
            arguments.args.is_empty()
                || arguments
                    .args
                    .first()
                    .is_some_and(|a| is_non_generator_iterable(checker, scope, a))
        }
        "dict" => {
            arguments.args.is_empty()
                || arguments.args.first().is_some_and(|a| match a {
                    Expr::Dict(d) => d.items.iter().all(|item| item.key.is_some()),
                    Expr::List(l) => l.elts.iter().all(|e| {
                        !e.is_starred_expr() && is_non_generator_iterable(checker, scope, e)
                    }),
                    Expr::Tuple(t) => t.elts.iter().all(|e| {
                        !e.is_starred_expr() && is_non_generator_iterable(checker, scope, e)
                    }),
                    _ => false,
                })
        }
        _ => false,
    }
}

fn is_literal_or_dtype_arg(expr: &Expr) -> bool {
    if is_scalar_literal_expr(expr) {
        return true;
    }
    match expr {
        Expr::Name(n) => matches!(n.id.as_str(), "int" | "float" | "bool" | "str" | "object"),
        Expr::List(l) => l.elts.iter().all(is_literal_or_dtype_arg),
        Expr::Tuple(t) => t.elts.iter().all(is_literal_or_dtype_arg),
        Expr::Dict(d) => d.items.iter().all(|item| {
            item.key.as_ref().is_some_and(is_literal_or_dtype_arg)
                && is_literal_or_dtype_arg(&item.value)
        }),
        _ => false,
    }
}

pub(crate) fn is_self_or_cls_receiver(expr: &Expr) -> bool {
    matches!(expr, Expr::Name(n) if matches!(n.id.as_str(), "self" | "cls"))
}

/// Rejects methods on `self`/`cls` and helper-object calls (e.g. `imputer.fillna(x)`,
/// `self.imputer.fillna(self.df)`, `cleaner.drop(df, "cost")`, `cleaner.dropna(other)`) where
/// a `DataFrame`-like method receives a non-literal argument that could be mutated in place.
pub(crate) fn helper_object_call_suspicious(
    checker: &Checker<'_>,
    attr: &ruff_python_ast::ExprAttribute,
    arguments: &Arguments,
) -> bool {
    if is_self_or_cls_receiver(&attr.value) {
        return true;
    }
    if is_module_name(checker, &attr.value) {
        return false;
    }
    if attr.attr.as_str() == "quantile" && attr.value.is_subscript_expr() {
        return false;
    }
    if matches!(
        attr.attr.as_str(),
        "drop"
            | "dropna"
            | "fillna"
            | "reset_index"
            | "set_index"
            | "sort_values"
            | "sort_index"
            | "copy"
            | "astype"
            | "head"
            | "tail"
            | "round"
            | "clip"
            | "shift"
            | "diff"
            | "pct_change"
            | "describe"
            | "count"
            | "nunique"
            | "unique"
            | "value_counts"
            | "sum"
            | "mean"
            | "std"
            | "var"
            | "min"
            | "max"
            | "median"
            | "quantile"
            | "abs"
            | "any"
            | "all"
            | "argmin"
            | "argmax"
            | "idxmin"
            | "idxmax"
            | "prod"
            | "cumsum"
            | "cumprod"
            | "cummin"
            | "cummax"
            | "to_numpy"
            | "to_dict"
            | "to_list"
            | "tolist"
            | "to_records"
            | "to_frame"
            | "item"
            | "rolling"
            | "expanding"
            | "ewm"
            | "resample"
            | "select"
            | "duplicated"
            | "isna"
            | "isnull"
            | "notna"
            | "notnull"
            | "keys"
            | "items"
            | "values"
            | "lower"
            | "upper"
            | "strip"
            | "slice"
            | "len"
    ) {
        return arguments
            .args
            .iter()
            .chain(arguments.keywords.iter().map(|kw| &kw.value))
            .any(|arg| !is_literal_or_dtype_arg(arg));
    }
    false
}

pub struct ReadsLaterHit<'a> {
    pub reading_step: &'a StmtFunctionDef,
}

/// Shared same-module pipeline step summary for `pandas/step-reads-later-column` and
/// `pandas/step-joins-existing-column`.
#[derive(Default)]
pub struct PipelineAnalysis<'a> {
    pub reads_later_hits: Vec<ReadsLaterHit<'a>>,
    pub joins_existing_hits: Vec<TextRange>,
    seen_reads_later: FxHashSet<TextRange>,
    seen_joins_existing: FxHashSet<TextRange>,
    next_state_id: u64,
    checked_join_pairs: FxHashSet<(u64, TextRange)>,
}

struct StepSummary<'a> {
    func: &'a StmtFunctionDef,
    reads: Vec<&'a str>,
    added_assign: Vec<&'a str>,
    added_join: Vec<(&'a str, TextRange)>,
    added_set: Rc<FxHashSet<&'a str>>,
    pure_reads_set: Rc<FxHashSet<&'a str>>,
    unknown_columns: bool,
    mutates_frame_inplace: bool,
}

impl<'a> StepSummary<'a> {
    fn from_frame_cols(
        func: &'a StmtFunctionDef,
        reads: Vec<&'a str>,
        frame_cols: FrameCols<'a>,
        mutates_frame_inplace: bool,
    ) -> Self {
        let mut added_set = FxHashSet::default();
        for &col in &frame_cols.added_assign {
            added_set.insert(col);
        }
        for &(col, _) in &frame_cols.added_join {
            added_set.insert(col);
        }
        let mut pure_reads_set = FxHashSet::default();
        for &col in &reads {
            if !added_set.contains(col) {
                pure_reads_set.insert(col);
            }
        }
        Self {
            func,
            reads,
            added_assign: frame_cols.added_assign,
            added_join: frame_cols.added_join,
            added_set: Rc::new(added_set),
            pure_reads_set: Rc::new(pure_reads_set),
            unknown_columns: frame_cols.unknown_columns,
            mutates_frame_inplace,
        }
    }
}

const MAX_SNAPSHOT_DEPTH: u8 = 64;

/// Persistent layered pipeline state: mutates in place when uniquely owned on small steps, and
/// shares immutable `StepSummary` column sets via `Rc` when branching or applying wide steps
/// (flattening at `MAX_SNAPSHOT_DEPTH`), bounding snapshot depth and retained memory across
/// branching and straight-line pipelines.
#[derive(Clone, Default)]
struct PipelineState<'a> {
    id: u64,
    parent: Option<Rc<Self>>,
    depth: u8,
    last_step: Option<TextRange>,
    step_added: Option<Rc<FxHashSet<&'a str>>>,
    step_reads: Option<(&'a StmtFunctionDef, Rc<FxHashSet<&'a str>>)>,
    known_added: FxHashSet<&'a str>,
    pending_reads: FxHashMap<&'a str, Vec<&'a StmtFunctionDef>>,
}

impl<'a> PipelineState<'a> {
    fn is_empty(&self) -> bool {
        self.parent.is_none()
            && self.step_added.is_none()
            && self.step_reads.is_none()
            && self.known_added.is_empty()
            && self.pending_reads.is_empty()
    }

    fn node_adds(&self, col: &str) -> bool {
        self.known_added.contains(col)
            || self.step_added.as_deref().is_some_and(|s| s.contains(col))
    }

    fn has_added(&self, col: &str) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.node_adds(col) {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn has_pending_read_for(&self, col: &str, func_range: TextRange) -> bool {
        if self.has_added(col) {
            return false;
        }
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node
                .pending_reads
                .get(col)
                .is_some_and(|v| v.iter().any(|f| f.range() == func_range))
            {
                return true;
            }
            if let Some((func, reads)) = &node.step_reads
                && func.range() == func_range
                && reads.contains(col)
            {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn has_any_pending_read(&self, col: &str) -> bool {
        if self.has_added(col) {
            return false;
        }
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.pending_reads.contains_key(col)
                || node
                    .step_reads
                    .as_ref()
                    .is_some_and(|(_, reads)| reads.contains(col))
            {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn for_each_pending_reader(&self, col: &str, mut f: impl FnMut(&'a StmtFunctionDef)) {
        if self.has_added(col) {
            return;
        }
        let mut cur = Some(self);
        while let Some(node) = cur {
            if let Some(readers) = node.pending_reads.get(col) {
                for &reader in readers {
                    f(reader);
                }
            }
            if let Some((func, reads)) = &node.step_reads
                && reads.contains(col)
            {
                f(func);
            }
            cur = node.parent.as_deref();
        }
    }

    fn mark_added(&mut self, col: &'a str) {
        self.known_added.insert(col);
        self.pending_reads.remove(col);
    }

    fn flatten(&self) -> Self {
        let mut chain = Vec::new();
        let mut cur = Some(self);
        while let Some(node) = cur {
            chain.push(node);
            cur = node.parent.as_deref();
        }
        let mut flat = Self {
            id: self.id,
            ..Self::default()
        };
        let mut seen: FxHashSet<(&'a str, TextRange)> = FxHashSet::default();
        for node in chain.into_iter().rev() {
            for (&col, readers) in &node.pending_reads {
                if !flat.known_added.contains(col) {
                    let entry = flat.pending_reads.entry(col).or_default();
                    for &r in readers {
                        if seen.insert((col, r.range())) {
                            entry.push(r);
                        }
                    }
                }
            }
            if let Some((func, reads)) = &node.step_reads {
                for &col in reads.iter() {
                    if !flat.known_added.contains(col) && seen.insert((col, func.range())) {
                        flat.pending_reads.entry(col).or_default().push(func);
                    }
                }
            }
            for &col in &node.known_added {
                flat.mark_added(col);
            }
            if let Some(added) = &node.step_added {
                for &col in added.iter() {
                    flat.mark_added(col);
                }
            }
        }
        flat
    }

    fn compact_if_deep(rc: &mut Rc<Self>) {
        if rc.depth >= MAX_SNAPSHOT_DEPTH {
            *rc = Rc::new(rc.flatten());
        }
    }

    fn fork_for_mutation(rc: &mut Rc<Self>, new_id: u64) -> &mut Self {
        if Rc::strong_count(rc) > 1 {
            if rc.depth >= MAX_SNAPSHOT_DEPTH {
                let mut flat = rc.flatten();
                flat.id = new_id;
                *rc = Rc::new(flat);
            } else {
                let parent = Rc::clone(rc);
                let depth = parent.depth + 1;
                *rc = Rc::new(Self {
                    id: new_id,
                    parent: Some(parent),
                    depth,
                    ..Self::default()
                });
            }
        }
        let mutable = Rc::make_mut(rc);
        mutable.id = new_id;
        mutable.last_step = None;
        mutable
    }

    fn push_step_delta(rc: &mut Rc<Self>, summary: &StepSummary<'a>, new_id: u64) {
        let step_added = (!summary.added_set.is_empty()).then(|| Rc::clone(&summary.added_set));
        let step_reads = (!summary.pure_reads_set.is_empty())
            .then(|| (summary.func, Rc::clone(&summary.pure_reads_set)));
        if rc.is_empty() {
            *rc = Rc::new(Self {
                id: new_id,
                last_step: Some(summary.func.range()),
                step_added,
                step_reads,
                ..Self::default()
            });
            return;
        }
        let parent = if rc.depth >= MAX_SNAPSHOT_DEPTH {
            Rc::new(rc.flatten())
        } else {
            Rc::clone(rc)
        };
        let depth = parent.depth + 1;
        *rc = Rc::new(Self {
            id: new_id,
            parent: Some(parent),
            depth,
            last_step: Some(summary.func.range()),
            step_added,
            step_reads,
            ..Self::default()
        });
    }
}

struct PipelineCtx<'a, 'b> {
    checker: &'b Checker<'a>,
    steps: &'b FxHashMap<&'a str, StepSummary<'a>>,
    func_scope: Option<ScopeId>,
}

impl<'a> PipelineAnalysis<'a> {
    pub fn analyze(checker: &Checker<'a>, module: &'a ModModule) -> Self {
        struct JoinFinder {
            found: bool,
        }
        impl<'a> Visitor<'a> for JoinFinder {
            fn visit_expr(&mut self, expr: &'a Expr) {
                if self.found {
                    return;
                }
                if let Expr::BinOp(binop) = expr {
                    let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
                    while let Some(cur) = stack.pop() {
                        if self.found {
                            return;
                        }
                        if let Expr::BinOp(inner) = cur {
                            stack.push(&inner.right);
                            stack.push(&inner.left);
                        } else {
                            self.visit_expr(cur);
                        }
                    }
                    return;
                }
                if let Expr::Call(call) = expr
                    && matches!(call.func.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "join")
                {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
        }
        let mut analysis = Self::default();
        let mut join_finder = JoinFinder { found: false };
        join_finder.visit_body(&module.body);
        if !join_finder.found {
            return analysis;
        }

        let steps = collect_same_module_steps(checker, &module.body);
        if steps.is_empty() {
            return analysis;
        }

        let module_ctx = PipelineCtx {
            checker,
            steps: &steps,
            func_scope: None,
        };
        analysis.check_pipeline_suite(&module_ctx, &module.body);

        for stmt in &module.body {
            if let Stmt::FunctionDef(func) = stmt {
                let scope_id = checker.scope_id_for_range(func.range());
                let func_ctx = PipelineCtx {
                    checker,
                    steps: &steps,
                    func_scope: scope_id,
                };
                if let Some(sid) = scope_id {
                    checker.with_eval_scope(sid, || {
                        analysis.check_pipeline_suite(&func_ctx, &func.body);
                    });
                } else {
                    analysis.check_pipeline_suite(&func_ctx, &func.body);
                }
            }
        }

        analysis
            .reads_later_hits
            .sort_by_key(|hit| hit.reading_step.start());
        analysis.joins_existing_hits.sort_by_key(Ranged::start);
        analysis
    }

    fn record_reads_later(&mut self, func: &'a StmtFunctionDef) {
        if self.seen_reads_later.insert(func.range()) {
            self.reads_later_hits
                .push(ReadsLaterHit { reading_step: func });
        }
    }

    fn record_joins_existing(&mut self, site: TextRange) {
        if self.seen_joins_existing.insert(site) {
            self.joins_existing_hits.push(site);
        }
    }

    fn alloc_state_id(&mut self) -> u64 {
        self.next_state_id += 1;
        self.next_state_id
    }

    fn apply_known_step(
        &mut self,
        state: &mut Rc<PipelineState<'a>>,
        name: &str,
        steps: &FxHashMap<&'a str, StepSummary<'a>>,
    ) {
        let Some(summary) = steps.get(name) else {
            if !state.is_empty() {
                *state = Rc::default();
            }
            return;
        };
        if summary.unknown_columns {
            if !state.is_empty() {
                *state = Rc::default();
            }
            return;
        }
        if !state.is_empty() && !summary.added_join.is_empty() {
            let already_checked = (Rc::strong_count(state) > 1
                || state.last_step == Some(summary.func.range()))
                && !self
                    .checked_join_pairs
                    .insert((state.id, summary.func.range()));
            if !already_checked {
                for &(col, site) in &summary.added_join {
                    if state.has_added(col) {
                        self.record_joins_existing(site);
                    }
                    state.for_each_pending_reader(col, |read_func| {
                        self.record_reads_later(read_func);
                    });
                }
            }
        }
        if state.last_step == Some(summary.func.range())
            || (summary.added_set.is_empty() && summary.pure_reads_set.is_empty())
        {
            return;
        }
        let use_shared_delta = state.is_empty()
            || Rc::strong_count(state) > 1
            || summary.added_set.len() + summary.pure_reads_set.len() > 64;
        if use_shared_delta {
            let new_id = self.alloc_state_id();
            PipelineState::push_step_delta(state, summary, new_id);
            return;
        }
        let needs_read_update = summary.reads.iter().any(|&col| {
            !state.has_added(col) && !state.has_pending_read_for(col, summary.func.range())
        });
        let needs_add_update = summary
            .added_assign
            .iter()
            .copied()
            .chain(summary.added_join.iter().map(|&(col, _)| col))
            .any(|col| !state.has_added(col) || state.has_any_pending_read(col));
        if !needs_read_update && !needs_add_update {
            return;
        }
        let to_read: Vec<&'a str> = summary
            .reads
            .iter()
            .copied()
            .filter(|&col| {
                !state.has_added(col) && !state.has_pending_read_for(col, summary.func.range())
            })
            .collect();
        let new_id = self.alloc_state_id();
        let mutable = PipelineState::fork_for_mutation(state, new_id);
        for col in to_read {
            let entry = mutable.pending_reads.entry(col).or_default();
            if !entry.iter().any(|f| f.range() == summary.func.range()) {
                entry.push(summary.func);
            }
        }
        for &col in &summary.added_assign {
            mutable.mark_added(col);
        }
        for &(col, _) in &summary.added_join {
            mutable.mark_added(col);
        }
        mutable.last_step = Some(summary.func.range());
    }

    fn check_pipeline_suite(&mut self, ctx: &PipelineCtx<'a, '_>, body: &'a [Stmt]) {
        if body_has_mutating_generator(ctx.checker, ctx.func_scope, body) {
            return;
        }
        let last_uses = collect_suite_last_uses(body);
        let mut expire_at: Vec<Vec<&'a str>> = vec![Vec::new(); body.len()];
        for (&name, &(last_idx, _)) in &last_uses {
            if let Some(bucket) = expire_at.get_mut(last_idx) {
                bucket.push(name);
            }
        }
        let mut states: FxHashMap<&'a str, Rc<PipelineState<'a>>> = FxHashMap::default();

        for (stmt_idx, stmt) in body.iter().enumerate() {
            let hint = MoveHint::new(stmt_idx, &last_uses, None);
            match stmt {
                Stmt::Pass(_) => {}
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    for_each_import_bound_name(stmt, &mut |bound| {
                        states.remove(bound);
                    });
                }
                Stmt::Global(_) | Stmt::Nonlocal(_) => states.clear(),
                Stmt::If(_)
                | Stmt::For(_)
                | Stmt::While(_)
                | Stmt::Try(_)
                | Stmt::Match(_)
                | Stmt::With(_) => {
                    if stmt_has_early_exit(stmt) {
                        states.clear();
                    } else {
                        invalidate_compound_in_pipeline(ctx, stmt, &mut states);
                    }
                }
                Stmt::FunctionDef(inner) => {
                    invalidate_func_def_in_pipeline(ctx, inner, &mut states);
                }
                Stmt::Delete(del) => {
                    invalidate_delete_in_pipeline(ctx, &del.targets, &mut states);
                }
                Stmt::Assign(assign) => {
                    self.handle_pipeline_assign(
                        ctx,
                        hint,
                        &assign.targets,
                        &assign.value,
                        &mut states,
                    );
                }
                Stmt::AnnAssign(ann) => {
                    invalidate_pipeline_expr_effects(ctx, &ann.annotation, None, &mut states);
                    if let Some(value) = ann.value.as_deref() {
                        let targets = std::slice::from_ref(ann.target.as_ref());
                        self.handle_pipeline_assign(ctx, hint, targets, value, &mut states);
                    } else {
                        invalidate_target_subexprs_in_pipeline(ctx, &ann.target, &mut states);
                    }
                }
                Stmt::AugAssign(aug) => {
                    invalidate_target_subexprs_in_pipeline(ctx, &aug.target, &mut states);
                    invalidate_pipeline_expr_effects(ctx, &aug.value, None, &mut states);
                    if !aug.target.is_name_expr() {
                        states.clear();
                    } else if let Some(root) = target_root_name(&aug.target) {
                        states.remove(root);
                    }
                }
                Stmt::Assert(assert_stmt) => {
                    invalidate_pipeline_expr_effects(ctx, &assert_stmt.test, None, &mut states);
                    if let Some(msg) = assert_stmt.msg.as_deref() {
                        invalidate_pipeline_expr_effects(ctx, msg, None, &mut states);
                    }
                }
                Stmt::Expr(expr_stmt) => {
                    self.eval_expr_with_prefix_and_effects(
                        ctx,
                        &expr_stmt.value,
                        &mut states,
                        hint,
                    );
                }
                Stmt::Return(ret) => {
                    if let Some(value) = ret.value.as_deref() {
                        self.eval_expr_with_prefix_and_effects(ctx, value, &mut states, hint);
                    }
                    break;
                }
                Stmt::Raise(_) => break,
                _ => states.clear(),
            }
            // Drop variables whose last reference occurred at `stmt_idx` in O(1) amortized time.
            for name in &expire_at[stmt_idx] {
                states.remove(name);
            }
        }
    }

    fn eval_expr_with_prefix_and_effects(
        &mut self,
        ctx: &PipelineCtx<'a, '_>,
        expr: &'a Expr,
        states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
        hint: MoveHint<'_, 'a>,
    ) {
        let extra = pipeline_expr_root_name(ctx, expr);
        let tracked = TrackedNames { states, extra };
        if let Some(prefix) = find_safe_pipeline_prefix(ctx, expr, tracked) {
            let _ = self.eval_expr_pipeline(ctx, prefix, states, hint);
        }
        if !invalidate_pipeline_expr_effects(ctx, expr, extra, states)
            && expr_calls_inplace_step(ctx, expr)
        {
            states.clear();
        }
    }

    fn handle_pipeline_assign(
        &mut self,
        ctx: &PipelineCtx<'a, '_>,
        hint: MoveHint<'_, 'a>,
        targets: &'a [Expr],
        value: &'a Expr,
        states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
    ) {
        let extra = pipeline_expr_root_name(ctx, value);
        let tracked = TrackedNames { states, extra };
        if expr_has_pipeline_effects(ctx, value, tracked)
            && let Some(prefix) = find_safe_pipeline_prefix(ctx, value, tracked)
        {
            let _ = self.eval_expr_pipeline(ctx, prefix, states, hint);
        }
        let mut invalidated = invalidate_pipeline_expr_effects(ctx, value, extra, states);
        for target in targets {
            if invalidate_target_subexprs_in_pipeline(ctx, target, states) {
                invalidated = true;
            }
        }
        let consume_name = match targets {
            [Expr::Name(target)] => Some(target.id.as_str()),
            _ => None,
        };
        let new_state = if invalidated {
            Rc::default()
        } else {
            self.eval_expr_pipeline(
                ctx,
                value,
                states,
                MoveHint::new(hint.stmt_idx, hint.last_uses, consume_name),
            )
        };
        if !invalidated && expr_calls_inplace_step(ctx, value) {
            // An in-place step may mutate aliased frames as well as its argument; `new_state`
            // is re-inserted for the assigned name immediately below.
            states.clear();
        }
        match targets {
            [Expr::Name(target)] => {
                if new_state.is_empty() {
                    states.remove(target.id.as_str());
                } else {
                    states.insert(target.id.as_str(), new_state);
                }
            }
            [Expr::Subscript(sub)] => {
                if let Some(root) = target_root_name(&sub.value) {
                    if let Some(col) = frame_write_literal_column(ctx.checker, sub, root) {
                        let needs_update = states
                            .get(root)
                            .is_none_or(|st| !st.has_added(col) || st.has_any_pending_read(col));
                        if needs_update {
                            let new_id = self.alloc_state_id();
                            PipelineState::fork_for_mutation(
                                states.entry(root).or_default(),
                                new_id,
                            )
                            .mark_added(col);
                        }
                    } else {
                        states.clear();
                    }
                } else {
                    states.clear();
                }
            }
            [Expr::Attribute(_)] => {
                // Attribute write such as `other.columns = [...]` can mutate an aliased frame.
                states.clear();
            }
            _ => {
                if targets.iter().any(|t| !t.is_name_expr())
                    || !matches!(value, Expr::Tuple(_) | Expr::List(_))
                {
                    states.clear();
                } else {
                    for target in targets {
                        collect_target_names(target, &mut |name| {
                            states.remove(name);
                        });
                    }
                }
            }
        }
    }

    fn eval_expr_pipeline(
        &mut self,
        ctx: &PipelineCtx<'a, '_>,
        expr: &'a Expr,
        states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
        move_hint: MoveHint<'_, 'a>,
    ) -> Rc<PipelineState<'a>> {
        let mut links: Vec<&'a Expr> = Vec::new();
        let mut cursor = expr;
        loop {
            match cursor {
                Expr::Subscript(sub) => {
                    links.push(cursor);
                    cursor = &sub.value;
                }
                Expr::Attribute(attr) => {
                    links.push(cursor);
                    cursor = &attr.value;
                }
                Expr::Call(call) => {
                    if let Expr::Attribute(attr) = call.func.as_ref() {
                        links.push(cursor);
                        cursor = &attr.value;
                    } else if let Expr::Name(fn_name) = call.func.as_ref()
                        && !is_step_shadowed(ctx.checker, ctx.func_scope, fn_name)
                        && ctx.steps.contains_key(fn_name.id.as_str())
                        && let Some(first_arg) = call.arguments.args.first()
                        && !first_arg.is_starred_expr()
                    {
                        links.push(cursor);
                        cursor = first_arg;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        let mut state: Rc<PipelineState<'a>> = match cursor {
            Expr::Name(name) => {
                let id = name.id.as_str();
                if move_hint.can_move(id) {
                    states.remove(id).unwrap_or_default()
                } else if let Some(existing) = states.get_mut(id) {
                    PipelineState::compact_if_deep(existing);
                    Rc::clone(existing)
                } else {
                    Rc::default()
                }
            }
            _ => Rc::default(),
        };
        for link in links.into_iter().rev() {
            match link {
                Expr::Subscript(_) | Expr::Attribute(_) => {
                    if !state.is_empty() {
                        state = Rc::default();
                    }
                }
                Expr::Call(call) => match call.func.as_ref() {
                    Expr::Attribute(attr) => match attr.attr.as_str() {
                        "pipe" => {
                            if let Some(Expr::Name(fn_name)) = call.arguments.args.first()
                                && lists_every_argument(&call.arguments)
                                && !is_step_shadowed(ctx.checker, ctx.func_scope, fn_name)
                                && ctx.steps.contains_key(fn_name.id.as_str())
                            {
                                self.apply_known_step(&mut state, fn_name.id.as_str(), ctx.steps);
                            } else if !state.is_empty() {
                                state = Rc::default();
                            }
                        }
                        m if is_column_preserving_frame_method(m, &call.arguments) => {}
                        "assign" if lists_every_argument(&call.arguments) => {
                            let needs_update = call.arguments.keywords.iter().any(|kw| {
                                kw.arg.as_deref().is_some_and(|col| {
                                    !state.has_added(col) || state.has_any_pending_read(col)
                                })
                            });
                            if needs_update {
                                let new_id = self.alloc_state_id();
                                let mutable = PipelineState::fork_for_mutation(&mut state, new_id);
                                for kw in &call.arguments.keywords {
                                    if let Some(col) = kw.arg.as_deref() {
                                        mutable.mark_added(col);
                                    }
                                }
                            }
                        }
                        _ => {
                            if !state.is_empty() {
                                state = Rc::default();
                            }
                        }
                    },
                    Expr::Name(fn_name) => {
                        self.apply_known_step(&mut state, fn_name.id.as_str(), ctx.steps);
                    }
                    _ => {
                        if !state.is_empty() {
                            state = Rc::default();
                        }
                    }
                },
                _ => {
                    if !state.is_empty() {
                        state = Rc::default();
                    }
                }
            }
        }
        state
    }
}

#[derive(Clone, Copy)]
struct MoveHint<'b, 'a> {
    stmt_idx: usize,
    last_uses: &'b FxHashMap<&'a str, (usize, usize)>,
    consume_name: Option<&'b str>,
}

impl<'b, 'a> MoveHint<'b, 'a> {
    fn new(
        stmt_idx: usize,
        last_uses: &'b FxHashMap<&'a str, (usize, usize)>,
        consume_name: Option<&'b str>,
    ) -> Self {
        Self {
            stmt_idx,
            last_uses,
            consume_name,
        }
    }

    fn can_move(&self, name: &str) -> bool {
        self.consume_name == Some(name)
            || self
                .last_uses
                .get(name)
                .is_some_and(|&(last_idx, count)| last_idx == self.stmt_idx && count == 1)
    }
}

fn collect_suite_last_uses(body: &[Stmt]) -> FxHashMap<&str, (usize, usize)> {
    struct UseCounter<'a, 'b> {
        stmt_idx: usize,
        last_uses: &'b mut FxHashMap<&'a str, (usize, usize)>,
    }
    impl<'a> Visitor<'a> for UseCounter<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(name) = expr {
                let entry = self.last_uses.entry(name.id.as_str()).or_insert((0, 0));
                if entry.0 == self.stmt_idx {
                    entry.1 += 1;
                } else {
                    *entry = (self.stmt_idx, 1);
                }
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut last_uses = FxHashMap::default();
    for (stmt_idx, stmt) in body.iter().enumerate() {
        let mut counter = UseCounter {
            stmt_idx,
            last_uses: &mut last_uses,
        };
        counter.visit_stmt(stmt);
    }
    last_uses
}

fn for_each_import_bound_name<'a>(stmt: &'a Stmt, out: &mut impl FnMut(&'a str)) {
    match stmt {
        Stmt::Import(imp) => {
            for alias in &imp.names {
                let bound = alias
                    .asname
                    .as_deref()
                    .unwrap_or_else(|| alias.name.as_str().split('.').next().unwrap_or(""));
                out(bound);
            }
        }
        Stmt::ImportFrom(imp) => {
            for alias in &imp.names {
                out(alias.asname.as_ref().unwrap_or(&alias.name).as_str());
            }
        }
        _ => {}
    }
}

fn invalidate_delete_in_pipeline<'a>(
    ctx: &PipelineCtx<'a, '_>,
    targets: &'a [Expr],
    states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
) {
    for target in targets {
        invalidate_target_subexprs_in_pipeline(ctx, target, states);
    }
    if targets.iter().any(|t| !t.is_name_expr()) {
        states.clear();
    } else {
        for target in targets {
            if let Some(root) = target_root_name(target) {
                states.remove(root);
            }
        }
    }
}

fn invalidate_func_def_in_pipeline<'a>(
    ctx: &PipelineCtx<'a, '_>,
    inner: &'a StmtFunctionDef,
    states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
) {
    if !inner.decorator_list.is_empty() {
        // Applying a decorator invokes it immediately and may mutate any tracked frame.
        states.clear();
        return;
    }
    states.remove(inner.name.as_str());
    for name in collect_nonlocal_names(inner) {
        states.remove(name);
    }
    for param in &inner.parameters {
        if let Some(default) = param.default() {
            invalidate_pipeline_expr_effects(ctx, default, None, states);
        }
        if let Some(ann) = param.annotation() {
            invalidate_pipeline_expr_effects(ctx, ann, None, states);
        }
    }
    if let Some(ret) = inner.returns.as_deref() {
        invalidate_pipeline_expr_effects(ctx, ret, None, states);
    }
}

fn expr_calls_inplace_step<'a>(ctx: &PipelineCtx<'a, '_>, expr: &'a Expr) -> bool {
    struct InplaceStepFinder<'a, 'b> {
        ctx: &'b PipelineCtx<'a, 'b>,
        found: bool,
    }
    impl<'a> Visitor<'a> for InplaceStepFinder<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::Call(call) = expr {
                let step_name = match call.func.as_ref() {
                    Expr::Name(n) => Some(n),
                    Expr::Attribute(attr) if attr.attr.as_str() == "pipe" => {
                        call.arguments.args.first().and_then(Expr::as_name_expr)
                    }
                    _ => None,
                };
                if let Some(n) = step_name
                    && !is_step_shadowed(self.ctx.checker, self.ctx.func_scope, n)
                    && self
                        .ctx
                        .steps
                        .get(n.id.as_str())
                        .is_some_and(|s| s.mutates_frame_inplace)
                {
                    self.found = true;
                    return;
                }
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = InplaceStepFinder { ctx, found: false };
    finder.visit_expr(expr);
    finder.found
}

fn invalidate_compound_in_pipeline<'a>(
    ctx: &PipelineCtx<'a, '_>,
    stmt: &'a Stmt,
    states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
) {
    let effects = collect_stmt_effects(ctx.checker, ctx.func_scope, stmt, &|name| {
        states.contains_key(name)
    });
    if effects.has_alias_mutation {
        states.clear();
        return;
    }
    for name in effects.mutated_names {
        states.remove(name);
    }
}

fn invalidate_target_subexprs_in_pipeline<'a>(
    ctx: &PipelineCtx<'a, '_>,
    target: &'a Expr,
    states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
) -> bool {
    match target {
        Expr::Subscript(sub) => {
            if slice_may_invoke_callable(ctx.checker, ctx.func_scope, &sub.slice) {
                states.clear();
                return true;
            }
            let a = invalidate_pipeline_expr_effects(ctx, &sub.value, None, states);
            let b = invalidate_pipeline_expr_effects(ctx, &sub.slice, None, states);
            a || b
        }
        Expr::Attribute(attr) => invalidate_pipeline_expr_effects(ctx, &attr.value, None, states),
        Expr::Tuple(t) => t.elts.iter().fold(false, |acc, elt| {
            acc | invalidate_target_subexprs_in_pipeline(ctx, elt, states)
        }),
        Expr::List(l) => l.elts.iter().fold(false, |acc, elt| {
            acc | invalidate_target_subexprs_in_pipeline(ctx, elt, states)
        }),
        Expr::Starred(s) => invalidate_target_subexprs_in_pipeline(ctx, &s.value, states),
        _ => false,
    }
}

fn is_lazy_mutating_map_or_filter(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    call: &ExprCall,
) -> bool {
    let Expr::Name(n) = call.func.as_ref() else {
        return false;
    };
    if !matches!(n.id.as_str(), "map" | "filter") || !is_unshadowed_builtin(checker, n, scope) {
        return false;
    }
    match call.arguments.args.first() {
        Some(Expr::NoneLiteral(_)) if n.id.as_str() == "filter" => false,
        Some(Expr::Name(fn_name))
            if matches!(
                fn_name.id.as_str(),
                "int" | "float" | "bool" | "str" | "abs" | "len"
            ) && is_unshadowed_builtin(checker, fn_name, scope) =>
        {
            false
        }
        _ => true,
    }
}

fn is_eager_iterable_consumer(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    call: &ExprCall,
) -> bool {
    match call.func.as_ref() {
        Expr::Name(n) => {
            matches!(
                n.id.as_str(),
                "list"
                    | "tuple"
                    | "set"
                    | "frozenset"
                    | "sum"
                    | "any"
                    | "all"
                    | "min"
                    | "max"
                    | "sorted"
            ) && is_unshadowed_builtin(checker, n, scope)
        }
        Expr::Attribute(attr) => {
            attr.attr.as_str() == "join" && attr.value.is_string_literal_expr()
        }
        _ => false,
    }
}

fn is_unused_local_target(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    target: &ExprName,
) -> bool {
    let Some(sid) = scope else {
        return false;
    };
    if sid == ScopeId::global() {
        return false;
    }
    let semantic = checker.semantic();
    if semantic.scopes[sid].kind.is_class() || checker.externally_rebound(sid, target.id.as_str()) {
        return false;
    }
    let mut found = false;
    for id in semantic.scopes[sid].get_all(target.id.as_str()) {
        let binding = semantic.binding(id);
        if binding.range == target.range() {
            found = true;
        }
        if binding.references().next().is_some() {
            return false;
        }
    }
    found
}

struct MutatingGenFinder<'a, 'b> {
    checker: &'b Checker<'a>,
    scope: Option<ScopeId>,
    unused_cache: FxHashMap<&'a str, bool>,
    found: bool,
}

impl<'a> MutatingGenFinder<'a, '_> {
    fn is_lazy_rhs(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Generator(_))
            || matches!(
                expr,
                Expr::Call(c) if is_lazy_mutating_map_or_filter(self.checker, self.scope, c)
            )
    }

    fn is_unused_target(&mut self, target: &'a ExprName) -> bool {
        let name = target.id.as_str();
        if let Some(&cached) = self.unused_cache.get(name) {
            return cached;
        }
        let unused = is_unused_local_target(self.checker, self.scope, target);
        self.unused_cache.insert(name, unused);
        unused
    }

    fn visit_eager_arg(&mut self, arg: &'a Expr) {
        match arg {
            Expr::Generator(gen_expr) => {
                self.visit_expr(&gen_expr.elt);
                for comp in &gen_expr.generators {
                    self.visit_expr(&comp.iter);
                    for cond in &comp.ifs {
                        self.visit_expr(cond);
                    }
                }
            }
            Expr::Call(inner)
                if is_lazy_mutating_map_or_filter(self.checker, self.scope, inner) =>
            {
                for a in &inner.arguments.args {
                    self.visit_expr(a);
                }
                for kw in &inner.arguments.keywords {
                    self.visit_expr(&kw.value);
                }
            }
            _ => self.visit_expr(arg),
        }
    }
}

impl<'a> Visitor<'a> for MutatingGenFinder<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        if let Stmt::Assign(assign) = stmt
            && let [Expr::Name(target)] = assign.targets.as_slice()
            && self.is_lazy_rhs(&assign.value)
            && self.is_unused_target(target)
        {
            self.visit_eager_arg(&assign.value);
            return;
        }
        if let Stmt::AnnAssign(ann) = stmt
            && let Expr::Name(target) = ann.target.as_ref()
            && let Some(value) = ann.value.as_deref()
            && self.is_lazy_rhs(value)
            && self.is_unused_target(target)
        {
            self.visit_expr(&ann.annotation);
            self.visit_eager_arg(value);
            return;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found || matches!(expr, Expr::Lambda(_)) {
            return;
        }
        if let Expr::BinOp(binop) = expr {
            let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
            while let Some(cur) = stack.pop() {
                if self.found {
                    return;
                }
                if let Expr::BinOp(inner) = cur {
                    stack.push(&inner.right);
                    stack.push(&inner.left);
                } else {
                    self.visit_expr(cur);
                }
            }
            return;
        }
        if let Expr::UnaryOp(unary) = expr {
            let mut cur: &'a Expr = &unary.operand;
            while let Expr::UnaryOp(inner) = cur {
                cur = &inner.operand;
            }
            self.visit_expr(cur);
            return;
        }
        match expr {
            Expr::Generator(gen_expr) => {
                if !generator_expr_body_is_pure(self.checker, self.scope, gen_expr) {
                    self.found = true;
                    return;
                }
            }
            Expr::Call(call) if is_eager_iterable_consumer(self.checker, self.scope, call) => {
                self.visit_expr(&call.func);
                let consumes_first = !matches!(
                    call.func.as_ref(),
                    Expr::Name(n)
                        if matches!(n.id.as_str(), "min" | "max") && call.arguments.args.len() != 1
                );
                if consumes_first && let Some(first) = call.arguments.args.first() {
                    self.visit_eager_arg(first);
                    for arg in call.arguments.args.iter().skip(1) {
                        self.visit_expr(arg);
                    }
                } else {
                    for arg in &call.arguments.args {
                        self.visit_expr(arg);
                    }
                }
                for kw in &call.arguments.keywords {
                    self.visit_expr(&kw.value);
                }
                return;
            }
            Expr::Call(call) if is_lazy_mutating_map_or_filter(self.checker, self.scope, call) => {
                self.found = true;
                return;
            }
            Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_) => {
                // Peel chained attribute/method/subscript accesses iteratively so long `.copy()`
                // chains stay O(1) stack depth in both debug and release builds.
                let mut pending: Vec<&'a Expr> = Vec::new();
                let mut cur = expr;
                loop {
                    match cur {
                        Expr::Call(call)
                            if !is_eager_iterable_consumer(self.checker, self.scope, call)
                                && !is_lazy_mutating_map_or_filter(
                                    self.checker,
                                    self.scope,
                                    call,
                                ) =>
                        {
                            for kw in call.arguments.keywords.iter().rev() {
                                pending.push(&kw.value);
                            }
                            for arg in call.arguments.args.iter().rev() {
                                pending.push(arg);
                            }
                            if let Expr::Attribute(attr) = call.func.as_ref() {
                                cur = &attr.value;
                            } else {
                                cur = &call.func;
                            }
                        }
                        Expr::Subscript(sub) => {
                            pending.push(&sub.slice);
                            cur = &sub.value;
                        }
                        Expr::Attribute(attr) => {
                            cur = &attr.value;
                        }
                        _ => break,
                    }
                }
                if !std::ptr::eq(cur, expr) {
                    self.visit_expr(cur);
                    while let Some(child) = pending.pop() {
                        if self.found {
                            return;
                        }
                        self.visit_expr(child);
                    }
                    return;
                }
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

pub(crate) fn body_has_mutating_generator<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    body: &'a [Stmt],
) -> bool {
    let mut finder = MutatingGenFinder {
        checker,
        scope,
        unused_cache: FxHashMap::default(),
        found: false,
    };
    finder.visit_body(body);
    finder.found
}

/// Checks whether a generator expression's own body/clauses are pure, without rejecting an
/// opaque outermost `comp.iter` (so `sum(v for v in xs)` does not disable analysis).
fn generator_expr_body_is_pure<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    gen_expr: &'a ruff_python_ast::ExprGenerator,
) -> bool {
    struct PureCheck<'a, 'b> {
        checker: &'b Checker<'a>,
        scope: Option<ScopeId>,
        impure: bool,
    }
    impl<'a> Visitor<'a> for PureCheck<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.impure {
                return;
            }
            if expr_has_implicit_iter_or_control_effect(self.checker, self.scope, expr) {
                self.impure = true;
                return;
            }
            match expr {
                Expr::Named(_) => {
                    self.impure = true;
                    return;
                }
                Expr::Subscript(sub)
                    if slice_may_invoke_callable(self.checker, self.scope, &sub.slice) =>
                {
                    self.impure = true;
                    return;
                }
                _ => {}
            }
            if inplace_mutated_name(expr).is_some() {
                self.impure = true;
                return;
            }
            if let Expr::Call(call) = expr
                && !is_safe_step_helper_call(
                    self.checker,
                    self.scope,
                    call,
                    KnownFrames::None,
                    &|_| false,
                )
            {
                self.impure = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    if generators_may_mutate(&gen_expr.generators) {
        return false;
    }
    let mut check = PureCheck {
        checker,
        scope,
        impure: false,
    };
    check.visit_expr(&gen_expr.elt);
    for (idx, comp) in gen_expr.generators.iter().enumerate() {
        if idx > 0 {
            check.visit_expr(&comp.iter);
        }
        for cond in &comp.ifs {
            check.visit_expr(cond);
        }
    }
    !check.impure
}

#[derive(Clone, Copy)]
struct TrackedNames<'a, 'b> {
    states: &'b FxHashMap<&'a str, Rc<PipelineState<'a>>>,
    extra: Option<&'a str>,
}

impl TrackedNames<'_, '_> {
    fn contains(&self, name: &str) -> bool {
        self.extra == Some(name) || self.states.contains_key(name)
    }
}

fn pipeline_expr_root_name<'a>(ctx: &PipelineCtx<'a, '_>, expr: &'a Expr) -> Option<&'a str> {
    let mut cursor = expr;
    let mut saw_step = false;
    loop {
        match cursor {
            Expr::Name(n) => return saw_step.then_some(n.id.as_str()),
            Expr::Attribute(a) => cursor = &a.value,
            Expr::Subscript(s) => cursor = &s.value,
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Attribute(a) => {
                    if a.attr.as_str() == "pipe"
                        && let Some(Expr::Name(fn_name)) = c.arguments.args.first()
                        && !is_step_shadowed(ctx.checker, ctx.func_scope, fn_name)
                        && ctx.steps.contains_key(fn_name.id.as_str())
                    {
                        saw_step = true;
                    }
                    cursor = &a.value;
                }
                Expr::Name(fn_name)
                    if !is_step_shadowed(ctx.checker, ctx.func_scope, fn_name)
                        && ctx.steps.contains_key(fn_name.id.as_str())
                        && let Some(first) = c.arguments.args.first()
                        && !first.is_starred_expr() =>
                {
                    saw_step = true;
                    cursor = first;
                }
                _ => return None,
            },
            _ => return None,
        }
    }
}

fn link_has_pipeline_effects<'a>(
    ctx: &PipelineCtx<'a, '_>,
    link: &'a Expr,
    tracked: TrackedNames<'a, '_>,
    base_info: &mut ChainBaseInfo<'a>,
) -> bool {
    match link {
        Expr::Attribute(attr) => {
            if matches!(
                attr.attr.as_str(),
                "attrs" | "at" | "iat" | "style" | "plot"
            ) {
                base_info.kind = ChainBaseKind::Unsafe;
            }
            false
        }
        Expr::Subscript(sub) => {
            slice_may_invoke_callable(ctx.checker, ctx.func_scope, &sub.slice)
                || expr_has_pipeline_effects(ctx, &sub.slice, tracked)
        }
        Expr::Call(call) => {
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return true;
            };
            is_inplace_method_call(call, attr)
                || !is_safe_pipeline_chain_link(ctx, call, attr, tracked, base_info)
                || call
                    .arguments
                    .args
                    .iter()
                    .any(|a| expr_has_pipeline_effects(ctx, a, tracked))
                || call
                    .arguments
                    .keywords
                    .iter()
                    .any(|kw| expr_has_pipeline_effects(ctx, &kw.value, tracked))
        }
        _ => expr_has_pipeline_effects(ctx, link, tracked),
    }
}

/// O(N) iterative prefix finder: peels chain links once and carries `ChainBaseInfo` forward
/// from base outward without rescanning inner receivers.
fn find_safe_pipeline_prefix<'a>(
    ctx: &PipelineCtx<'a, '_>,
    expr: &'a Expr,
    tracked: TrackedNames<'a, '_>,
) -> Option<&'a Expr> {
    let mut links: Vec<&'a Expr> = Vec::new();
    let mut cursor = expr;
    loop {
        match cursor {
            Expr::Call(call)
                if matches!(
                    call.func.as_ref(),
                    Expr::Attribute(attr) if !is_module_name(ctx.checker, &attr.value)
                ) =>
            {
                let Expr::Attribute(attr) = call.func.as_ref() else {
                    break;
                };
                links.push(cursor);
                cursor = &attr.value;
            }
            Expr::Subscript(sub) => {
                links.push(cursor);
                cursor = &sub.value;
            }
            Expr::Attribute(attr) => {
                links.push(cursor);
                cursor = &attr.value;
            }
            _ => break,
        }
    }
    if expr_has_pipeline_effects(ctx, cursor, tracked) {
        return None;
    }
    let mut base_info = ChainBaseInfo::for_pipeline(ctx, cursor, tracked);
    let mut last_safe = cursor;
    for link in links.into_iter().rev() {
        if link_has_pipeline_effects(ctx, link, tracked, &mut base_info) {
            break;
        }
        last_safe = link;
    }
    Some(last_safe)
}

fn expr_has_pipeline_effects<'a>(
    ctx: &PipelineCtx<'a, '_>,
    expr: &'a Expr,
    tracked: TrackedNames<'a, '_>,
) -> bool {
    let mut alias_mutated = false;
    let mut walrus_targets = Vec::new();
    let mut scan = PipelineExprEffectScan {
        ctx,
        tracked,
        alias_mutated: &mut alias_mutated,
        walrus_targets: &mut walrus_targets,
        depth: 0,
    };
    scan.visit_expr(expr);
    alias_mutated || walrus_targets.iter().any(|name| tracked.contains(name))
}

struct PipelineExprEffectScan<'a, 'b> {
    ctx: &'b PipelineCtx<'a, 'b>,
    tracked: TrackedNames<'a, 'b>,
    alias_mutated: &'b mut bool,
    walrus_targets: &'b mut Vec<&'a str>,
    depth: u16,
}

impl<'a> Visitor<'a> for PipelineExprEffectScan<'a, '_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if *self.alias_mutated {
            return;
        }
        if self.depth >= MAX_STEP_SCAN_DEPTH {
            *self.alias_mutated = true;
            return;
        }
        if let Expr::BinOp(binop) = expr {
            let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
            while let Some(cur) = stack.pop() {
                if *self.alias_mutated {
                    return;
                }
                if let Expr::BinOp(inner) = cur {
                    stack.push(&inner.right);
                    stack.push(&inner.left);
                } else {
                    self.visit_expr(cur);
                }
            }
            return;
        }
        if expr_has_implicit_iter_or_control_effect(self.ctx.checker, self.ctx.func_scope, expr) {
            *self.alias_mutated = true;
            return;
        }
        if let Expr::Named(named) = expr {
            collect_target_names(&named.target, &mut |name| {
                self.walrus_targets.push(name);
            });
        }
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attr) = call.func.as_ref()
            && matches!(
                attr.value.as_ref(),
                Expr::Call(inner)
                    if matches!(
                        inner.func.as_ref(),
                        Expr::Attribute(inner_attr)
                            if !is_module_name(self.ctx.checker, &inner_attr.value)
                    )
            )
        {
            self.depth += 1;
            self.visit_attr_call_chain(call, attr);
            self.depth -= 1;
            return;
        }
        if inplace_mutated_name(expr).is_some() {
            *self.alias_mutated = true;
            return;
        }
        if let Expr::Call(call) = expr
            && !is_safe_pipeline_call(self.ctx, call, self.tracked)
        {
            *self.alias_mutated = true;
            return;
        }
        self.depth += 1;
        visitor::walk_expr(self, expr);
        self.depth -= 1;
    }
}

impl<'a> PipelineExprEffectScan<'a, '_> {
    fn visit_attr_call_chain(
        &mut self,
        outer_call: &'a ExprCall,
        outer_attr: &'a ruff_python_ast::ExprAttribute,
    ) {
        let (base, chain) = peel_attr_call_chain(self.ctx.checker, outer_call, outer_attr);
        self.visit_expr(base);
        if *self.alias_mutated {
            return;
        }
        let mut base_info = ChainBaseInfo::for_pipeline(self.ctx, base, self.tracked);
        for (link_call, link_attr) in chain.into_iter().rev() {
            if is_inplace_method_call(link_call, link_attr)
                || !is_safe_pipeline_chain_link(
                    self.ctx,
                    link_call,
                    link_attr,
                    self.tracked,
                    &mut base_info,
                )
            {
                *self.alias_mutated = true;
                return;
            }
            for arg in &link_call.arguments.args {
                self.visit_expr(arg);
                if *self.alias_mutated {
                    return;
                }
            }
            for kw in &link_call.arguments.keywords {
                self.visit_expr(&kw.value);
                if *self.alias_mutated {
                    return;
                }
            }
        }
    }
}

fn is_flat_name_unpack_target(expr: &Expr) -> bool {
    match expr {
        Expr::Tuple(t) => t.elts.iter().all(Expr::is_name_expr),
        Expr::List(l) => l.elts.iter().all(Expr::is_name_expr),
        _ => false,
    }
}

fn is_safe_unpack_value<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    target: &Expr,
    value: &'a Expr,
) -> bool {
    if target.is_name_expr() {
        return true;
    }
    let target_elts = match target {
        Expr::Tuple(t) => t.elts.as_slice(),
        Expr::List(l) => l.elts.as_slice(),
        _ => return false,
    };
    if is_flat_name_unpack_target(target) {
        return is_non_generator_iterable(checker, scope, value);
    }
    let val_elts = match value {
        Expr::Tuple(t) => t.elts.as_slice(),
        Expr::List(l) => l.elts.as_slice(),
        _ => return false,
    };
    val_elts.len() == target_elts.len()
        && !val_elts.iter().any(Expr::is_starred_expr)
        && target_elts
            .iter()
            .zip(val_elts)
            .all(|(t, v)| is_safe_unpack_value(checker, scope, t, v))
}

fn is_safe_unpack_iter<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    target: &Expr,
    iter: &'a Expr,
) -> bool {
    if target.is_name_expr() {
        return is_non_generator_iterable(checker, scope, iter);
    }
    match iter {
        Expr::List(l) => l
            .elts
            .iter()
            .all(|e| !e.is_starred_expr() && is_safe_unpack_value(checker, scope, target, e)),
        Expr::Tuple(t) => t
            .elts
            .iter()
            .all(|e| !e.is_starred_expr() && is_safe_unpack_value(checker, scope, target, e)),
        Expr::Set(s) => s
            .elts
            .iter()
            .all(|e| !e.is_starred_expr() && is_safe_unpack_value(checker, scope, target, e)),
        Expr::Call(call) if is_flat_name_unpack_target(target) => {
            matches!(
                call.func.as_ref(),
                Expr::Name(n)
                    if matches!(n.id.as_str(), "enumerate" | "zip")
                        && is_unshadowed_builtin(checker, n, scope)
            ) && call
                .arguments
                .args
                .iter()
                .all(|a| !a.is_starred_expr() && is_non_generator_iterable(checker, scope, a))
        }
        _ => false,
    }
}

pub(crate) fn comprehension_iter_may_mutate<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    generators: &'a [ruff_python_ast::Comprehension],
) -> bool {
    generators_may_mutate(generators)
        || generators
            .iter()
            .any(|g| !is_safe_unpack_iter(checker, scope, &g.target, &g.iter))
}

fn expr_has_implicit_iter_or_control_effect<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    match expr {
        Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Await(_) => true,
        Expr::Starred(s) => !is_non_generator_iterable(checker, scope, &s.value),
        Expr::Dict(d) => d.items.iter().any(|item| {
            item.key.is_none() && !is_non_generator_iterable(checker, scope, &item.value)
        }),
        Expr::Compare(cmp) => cmp
            .ops
            .iter()
            .zip(cmp.operands.iter().skip(1))
            .any(|(op, rhs)| {
                matches!(op, CmpOp::In | CmpOp::NotIn)
                    && !is_non_generator_iterable(checker, scope, rhs)
            }),
        Expr::ListComp(c) => comprehension_iter_may_mutate(checker, scope, &c.generators),
        Expr::SetComp(c) => comprehension_iter_may_mutate(checker, scope, &c.generators),
        Expr::DictComp(c) => comprehension_iter_may_mutate(checker, scope, &c.generators),
        Expr::Generator(c) => comprehension_iter_may_mutate(checker, scope, &c.generators),
        Expr::Subscript(sub) => slice_may_invoke_callable(checker, scope, &sub.slice),
        _ => false,
    }
}

/// Reset-by-default expression effect check for pipelines: clears tracked state on any in-place
/// mutation, walrus rebinding, or non-allowlisted call (including closures and unknown helpers).
fn invalidate_pipeline_expr_effects<'a>(
    ctx: &PipelineCtx<'a, '_>,
    expr: &'a Expr,
    extra: Option<&'a str>,
    states: &mut FxHashMap<&'a str, Rc<PipelineState<'a>>>,
) -> bool {
    let mut alias_mutated = false;
    let mut walrus_targets: Vec<&'a str> = Vec::new();
    let tracked = TrackedNames { states, extra };
    let mut scan = PipelineExprEffectScan {
        ctx,
        tracked,
        alias_mutated: &mut alias_mutated,
        walrus_targets: &mut walrus_targets,
        depth: 0,
    };
    scan.visit_expr(expr);
    if alias_mutated {
        states.clear();
        return true;
    }
    let mut touched_tracked = false;
    for name in walrus_targets {
        if states.remove(name).is_some() {
            touched_tracked = true;
        }
    }
    touched_tracked
}

fn is_step_shadowed(checker: &Checker<'_>, func_scope: Option<ScopeId>, name: &ExprName) -> bool {
    let semantic = checker.semantic();
    if let Some(bid) = semantic.resolve_name(name)
        && semantic.binding(bid).scope != ScopeId::global()
    {
        return true;
    }
    func_scope.is_some_and(|sid| semantic.scopes[sid].get(name.id.as_str()).is_some())
}

fn is_direct_frame_subscript(
    checker: &Checker<'_>,
    sub: &ExprSubscript,
    frames: KnownFrames<'_, '_>,
) -> bool {
    if let Expr::Name(n) = sub.value.as_ref()
        && frames.contains(n.id.as_str())
        && sub.slice.is_string_literal_expr()
    {
        return true;
    }
    if let Expr::Attribute(attr) = sub.value.as_ref()
        && matches!(attr.attr.as_str(), "loc" | "iloc")
        && let Expr::Name(n) = attr.value.as_ref()
        && frames.contains(n.id.as_str())
    {
        return is_column_loc_slice(checker, sub, Some(n.id.as_str()), frames);
    }
    false
}

/// Non-recursive check that `expr` evaluates to a non-callable value (`DataFrame`, `Series`, or
/// scalar). Never recurses into call arguments or nested `all_assignments_match`, preventing
/// cycles like `cost = cost.to_frame().assign(cost=cost)` and exponential fan-out.
fn is_directly_non_callable_value(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    expr: &Expr,
    frames: KnownFrames<'_, '_>,
) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::FString(_)
        | Expr::List(_)
        | Expr::Tuple(_)
        | Expr::Set(_)
        | Expr::Dict(_)
        | Expr::BinOp(_)
        | Expr::UnaryOp(_)
        | Expr::Compare(_) => true,
        Expr::Subscript(sub) => is_direct_frame_subscript(checker, sub, frames),
        Expr::Named(n) => is_directly_non_callable_value(checker, scope, &n.value, frames),
        Expr::Call(call) => is_non_callable_outer_call(checker, scope, call, frames),
        _ => false,
    }
}

fn is_single_axis_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(n) => matches!(
            &n.value,
            ruff_python_ast::Number::Int(i) if i.as_u8().is_some_and(|v| v <= 1)
        ),
        Expr::StringLiteral(s) => matches!(s.value.to_str(), "index" | "columns" | "rows"),
        _ => false,
    }
}

fn has_single_axis_reduction_args(arguments: &Arguments) -> bool {
    lists_every_argument(arguments)
        && arguments.args.first().is_none_or(is_single_axis_literal)
        && arguments
            .find_keyword("axis")
            .is_none_or(|kw| is_single_axis_literal(&kw.value))
}

fn is_tracked_2d_frame_expr(
    checker: &Checker<'_>,
    expr: &Expr,
    frames: KnownFrames<'_, '_>,
) -> bool {
    let mut ctx = DfProvenanceCtx::default();
    let mut cursor = expr;
    loop {
        match cursor {
            Expr::Name(n) => return frames.contains(n.id.as_str()),
            Expr::Subscript(s) => {
                if let Expr::Attribute(attr) = s.value.as_ref()
                    && attr.attr.as_str() == "loc"
                    && let Expr::Tuple(tuple) = s.slice.as_ref()
                    && let [rows, Expr::List(cols)] = tuple.elts.as_slice()
                    && cols.elts.iter().all(Expr::is_string_literal_expr)
                    && (rows.is_slice_expr()
                        || is_strict_boolean_mask_ctx(
                            checker,
                            rows,
                            loose_chain_root_name(&attr.value),
                            frames,
                            &mut ctx,
                        ))
                {
                    cursor = &attr.value;
                } else if is_row_filter_subscript_ctx(checker, s, frames, &mut ctx) {
                    cursor = match s.value.as_ref() {
                        Expr::Attribute(attr) if attr.attr.as_str() == "loc" => &attr.value,
                        other => other,
                    };
                } else if matches!(
                    s.slice.as_ref(),
                    Expr::List(l) if l.elts.iter().all(Expr::is_string_literal_expr)
                ) {
                    cursor = &s.value;
                } else {
                    return false;
                }
            }
            Expr::Call(c) => {
                if let Expr::Attribute(attr) = c.func.as_ref()
                    && matches!(
                        attr.attr.as_str(),
                        "copy"
                            | "head"
                            | "tail"
                            | "dropna"
                            | "fillna"
                            | "ffill"
                            | "bfill"
                            | "astype"
                            | "sort_values"
                            | "sort_index"
                            | "reset_index"
                            | "set_index"
                            | "rename"
                            | "drop"
                            | "assign"
                            | "abs"
                            | "round"
                            | "clip"
                    )
                {
                    cursor = &attr.value;
                } else {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn is_deferred_col_method(method: &str) -> bool {
    matches!(
        method,
        "abs"
            | "round"
            | "clip"
            | "fillna"
            | "dropna"
            | "astype"
            | "isna"
            | "notna"
            | "isnull"
            | "notnull"
            | "isin"
            | "between"
            | "gt"
            | "ge"
            | "lt"
            | "le"
            | "eq"
            | "ne"
            | "add"
            | "sub"
            | "mul"
            | "div"
            | "truediv"
            | "floordiv"
            | "mod"
            | "pow"
            | "shift"
            | "diff"
            | "pct_change"
            | "cumsum"
            | "cumprod"
            | "cummin"
            | "cummax"
            | "sum"
            | "mean"
            | "std"
            | "var"
            | "min"
            | "max"
            | "median"
            | "lower"
            | "upper"
            | "strip"
            | "lstrip"
            | "rstrip"
            | "contains"
            | "startswith"
            | "endswith"
            | "slice"
            | "len"
    )
}

fn is_pd_col_chain(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut cur = expr;
    loop {
        match cur {
            Expr::Call(call) if is_pandas_function(checker, &call.func, "col") => return true,
            Expr::Call(call) => {
                let Expr::Attribute(attr) = call.func.as_ref() else {
                    return false;
                };
                if !is_deferred_col_method(attr.attr.as_str()) {
                    return false;
                }
                cur = &attr.value;
            }
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "str" | "dt" | "cat") => {
                cur = &attr.value;
            }
            _ => return false,
        }
    }
}

fn is_non_callable_outer_call(
    checker: &Checker<'_>,
    scope: Option<ScopeId>,
    call: &ExprCall,
    frames: KnownFrames<'_, '_>,
) -> bool {
    match call.func.as_ref() {
        Expr::Name(n) => {
            is_direct_pandas_constructor_or_col(checker, &call.func)
                || (is_unshadowed_builtin(checker, n, scope)
                    && match n.id.as_str() {
                        "len" | "abs" | "round" => true,
                        "sum" => {
                            call.arguments.args.len() <= 1
                                && call.arguments.find_keyword("start").is_none()
                        }
                        "min" | "max" => {
                            !call.arguments.args.is_empty()
                                && call.arguments.args.iter().all(is_scalar_literal_expr)
                                && call.arguments.keywords.iter().all(|kw| {
                                    kw.arg.as_deref() == Some("default")
                                        && is_scalar_literal_expr(&kw.value)
                                })
                        }
                        _ => false,
                    })
        }
        Expr::Attribute(attr) => {
            if is_non_pandas_numpy_module(checker, &attr.value) {
                return false;
            }
            match attr.attr.as_str() {
                "min" | "max" | "sum" => {
                    is_pd_col_chain(checker, &attr.value)
                        || (is_module_name(checker, &attr.value)
                            && checker.resolves_unambiguously_to_module(&attr.value, "numpy")
                            && call.arguments.args.len() == 1
                            && call.arguments.keywords.is_empty()
                            && call.arguments.args.first().is_some_and(|arg| {
                                is_scalar_literal_expr(arg) && !arg.is_none_literal_expr()
                            }))
                        || (has_single_axis_reduction_args(&call.arguments)
                            && (is_tracked_2d_frame_expr(checker, &attr.value, frames)
                                || receiver_is_provably_dataframe(checker, &attr.value, frames)))
                }
                "assign" | "to_frame" | "join" | "copy" | "head" | "tail" | "fillna" | "dropna"
                | "astype" | "sort_values" | "sort_index" | "reset_index" | "set_index"
                | "DataFrame" | "Series" | "col" | "mean" | "std" | "var" | "median" | "abs"
                | "round" | "clip" | "isna" | "notna" | "isin" => true,
                m if is_deferred_col_method(m) && is_pd_col_chain(checker, &attr.value) => true,
                _ => false,
            }
        }
        _ => false,
    }
}

fn is_provably_non_callable_assign_value<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    expr: &'a Expr,
    frames: KnownFrames<'_, '_>,
) -> bool {
    if is_directly_non_callable_value(checker, scope, expr, frames) {
        return true;
    }
    expr.is_name_expr()
        && !is_ambiguous_global_star_binding(checker, expr)
        && !has_excessive_bindings(checker, expr)
        && checker.all_assignments_match(expr, |rhs| {
            is_directly_non_callable_value(checker, scope, rhs, frames)
        })
}

fn is_column_preserving_frame_method(method: &str, arguments: &Arguments) -> bool {
    match method {
        "copy" | "head" | "tail" | "fillna" | "astype" => {
            !has_inplace_or_variadic_kwargs(arguments)
        }
        "dropna" => is_row_only_dropna(arguments),
        "query" => !has_inplace_or_variadic_kwargs(arguments) && is_safe_query_arguments(arguments),
        "sort_index" => is_column_preserving_sort(arguments, 0),
        "sort_values" => is_column_preserving_sort(arguments, 1),
        _ => false,
    }
}

fn is_direct_arithmetic_mod_lhs(checker: &Checker<'_>, expr: &Expr, frame_name: &str) -> bool {
    match expr {
        Expr::NumberLiteral(_) | Expr::UnaryOp(_) => true,
        Expr::BinOp(b) => {
            matches!(
                b.op,
                Operator::Sub | Operator::Div | Operator::FloorDiv | Operator::Pow
            ) || (b.op == Operator::Add
                && (b.left.is_number_literal_expr() || b.right.is_number_literal_expr()))
        }
        Expr::Subscript(sub) => {
            sub.slice.is_string_literal_expr()
                && matches!(sub.value.as_ref(), Expr::Name(n) if n.id.as_str() == frame_name)
        }
        _ => is_pd_col_chain(checker, expr),
    }
}

fn is_arithmetic_mod_lhs<'a>(checker: &Checker<'a>, expr: &'a Expr, frame_name: &str) -> bool {
    if is_direct_arithmetic_mod_lhs(checker, expr, frame_name) {
        return true;
    }
    let Expr::Name(name) = expr else {
        return false;
    };
    let semantic = checker.semantic();
    if let Some(id) = semantic.resolve_name(name) {
        let binding = semantic.binding(id);
        if (binding.scope != ScopeId::global()
            || !semantic.scopes[ScopeId::global()].uses_star_imports())
            && is_sole_scope_binding(semantic, id, name.id.as_str())
            && !checker.externally_rebound(binding.scope, name.id.as_str())
            && semantic.rebinding_scopes(id).is_none()
        {
            let ann = match (&binding.kind, binding.statement(semantic)) {
                (BindingKind::Argument, Some(Stmt::FunctionDef(function))) => function
                    .parameters
                    .iter_non_variadic_params()
                    .find(|param| param.identifier() == binding.range)
                    .and_then(|param| param.annotation()),
                (BindingKind::Assignment | BindingKind::Annotation, Some(Stmt::AnnAssign(a))) => {
                    Some(a.annotation.as_ref())
                }
                _ => None,
            };
            if let Some(a) = ann {
                let base = map_subscript(a);
                if semantic
                    .resolve_qualified_name(base)
                    .is_some_and(|qn| match qn.segments() {
                        ["", "int" | "float" | "complex"] => true,
                        ["pandas", "Series"] => {
                            checker.resolves_unambiguously_to_module(base, "pandas")
                        }
                        ["numpy", "ndarray"] => {
                            checker.resolves_unambiguously_to_module(base, "numpy")
                        }
                        _ => false,
                    })
                {
                    return true;
                }
            }
        }
    }
    !is_ambiguous_global_star_binding(checker, expr)
        && !has_excessive_bindings(checker, expr)
        && checker.all_assignments_match(expr, |rhs| {
            is_direct_arithmetic_mod_lhs(checker, rhs, frame_name)
        })
}

fn is_safe_assign_arguments<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    arguments: &'a Arguments,
    frames: KnownFrames<'_, '_>,
) -> bool {
    lists_every_argument(arguments)
        && arguments
            .keywords
            .iter()
            .all(|kw| is_provably_non_callable_assign_value(checker, scope, &kw.value, frames))
}

fn is_frame_or_series_preserving_method(method: &str) -> bool {
    matches!(
        method,
        "copy"
            | "head"
            | "tail"
            | "assign"
            | "dropna"
            | "fillna"
            | "ffill"
            | "bfill"
            | "astype"
            | "sort_values"
            | "sort_index"
            | "reset_index"
            | "set_index"
            | "drop"
            | "drop_duplicates"
            | "rename"
            | "reindex"
            | "replace"
            | "clip"
            | "abs"
            | "round"
            | "shift"
            | "diff"
            | "pct_change"
            | "to_frame"
            | "join"
            | "merge"
            | "query"
            | "pipe"
    )
}

fn is_groupby_reduction_call(attr: &ruff_python_ast::ExprAttribute) -> bool {
    matches!(
        attr.attr.as_str(),
        "sum" | "mean" | "std" | "var" | "min" | "max" | "median" | "first" | "last" | "count"
    ) && matches!(
        attr.value.as_ref(),
        Expr::Call(inner)
            if matches!(inner.func.as_ref(), Expr::Attribute(gb) if gb.attr.as_str() == "groupby")
    )
}

fn chain_roots_at_pandas_constructor(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut cursor = expr;
    let mut saw_column_extract = false;
    loop {
        match cursor {
            Expr::Call(call) => {
                if is_pandas_function(checker, &call.func, "DataFrame")
                    || is_pandas_function(checker, &call.func, "col")
                {
                    return true;
                }
                if is_pandas_function(checker, &call.func, "Series") {
                    return !saw_column_extract;
                }
                let Expr::Attribute(attr) = call.func.as_ref() else {
                    return false;
                };
                if is_frame_or_series_preserving_method(attr.attr.as_str()) {
                    if attr.attr.as_str() == "to_frame" {
                        saw_column_extract = false;
                    }
                    cursor = &attr.value;
                } else if is_groupby_reduction_call(attr)
                    && let Expr::Call(inner) = attr.value.as_ref()
                    && let Expr::Attribute(gb) = inner.func.as_ref()
                {
                    cursor = &gb.value;
                } else {
                    return false;
                }
            }
            Expr::Attribute(a) => match a.attr.as_str() {
                "str" | "dt" | "cat" | "T" => cursor = &a.value,
                _ => return false,
            },
            Expr::Subscript(s) => {
                if let Expr::Attribute(attr) = s.value.as_ref() {
                    if (attr.attr.as_str() == "iloc" && s.slice.is_slice_expr())
                        || (attr.attr.as_str() == "loc"
                            && is_row_filter_subscript(checker, s, KnownFrames::None))
                    {
                        cursor = &attr.value;
                    } else if attr.attr.as_str() == "loc"
                        && !saw_column_extract
                        && is_column_loc_slice(
                            checker,
                            s,
                            loose_chain_root_name(&attr.value),
                            KnownFrames::None,
                        )
                    {
                        saw_column_extract = true;
                        cursor = &attr.value;
                    } else {
                        return false;
                    }
                } else if is_row_filter_subscript(checker, s, KnownFrames::None)
                    || matches!(
                        s.slice.as_ref(),
                        Expr::List(l) if l.elts.iter().all(Expr::is_string_literal_expr)
                    )
                {
                    cursor = &s.value;
                } else if !saw_column_extract && s.slice.is_string_literal_expr() {
                    saw_column_extract = true;
                    cursor = &s.value;
                } else {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn expr_contains_tracked_name(expr: &Expr, is_tracked: &dyn Fn(&str) -> bool) -> bool {
    struct TrackedNameFinder<'b> {
        is_tracked: &'b dyn Fn(&str) -> bool,
        found: bool,
    }
    impl<'a> Visitor<'a> for TrackedNameFinder<'_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::BinOp(binop) = expr {
                let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
                while let Some(cur) = stack.pop() {
                    if self.found {
                        return;
                    }
                    if let Expr::BinOp(inner) = cur {
                        stack.push(&inner.right);
                        stack.push(&inner.left);
                    } else {
                        self.visit_expr(cur);
                    }
                }
                return;
            }
            if let Expr::Name(n) = expr
                && (self.is_tracked)(n.id.as_str())
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = TrackedNameFinder {
        is_tracked,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

fn helper_method_takes_tracked_arg(
    checker: &Checker<'_>,
    attr: &ruff_python_ast::ExprAttribute,
    arguments: &Arguments,
    known: KnownFrames<'_, '_>,
    is_tracked: impl Fn(&str) -> bool,
) -> bool {
    if arguments.is_empty()
        || is_module_name(checker, &attr.value)
        || attr.attr.as_str() == "pipe"
        || (attr.attr.as_str() == "join" && attr.value.is_string_literal_expr())
        || pandas_chain_root(checker, &attr.value, known).is_some_and(&is_tracked)
        || (attr.attr.as_str() == "assign"
            && chain_roots_at_pandas_constructor(checker, &attr.value))
    {
        return false;
    }
    arguments
        .args
        .iter()
        .chain(arguments.keywords.iter().map(|kw| &kw.value))
        .any(|arg| expr_contains_tracked_name(arg, &is_tracked))
}

/// Loose syntactic root lookup used only for identifying the candidate frame root inside boolean
/// mask checks (never trusted on its own as a safe pandas receiver).
fn loose_chain_root_name(expr: &Expr) -> Option<&str> {
    let mut cursor = expr;
    loop {
        match cursor {
            Expr::Name(n) => return Some(n.id.as_str()),
            Expr::Attribute(a) => cursor = &a.value,
            Expr::Subscript(s) => cursor = &s.value,
            Expr::Call(c) => {
                let Expr::Attribute(a) = c.func.as_ref() else {
                    return None;
                };
                cursor = &a.value;
            }
            _ => return None,
        }
    }
}

/// Strict frame/Series-preserving chain root lookup (allowlist): only steps through known pandas
/// accessors (`str`/`dt`/`cat`/`T`), column/row-filter subscripts (never `.iloc`, scalar
/// `.loc[row, col]`, positional `[0]`, `.values[0]`, `.index[0]`, or arbitrary attributes), and
/// known frame/Series-preserving methods.
fn pandas_chain_root<'a>(
    checker: &Checker<'_>,
    expr: &'a Expr,
    known_frames: KnownFrames<'_, '_>,
) -> Option<&'a str> {
    let mut cursor = expr;
    let mut saw_column_extract = false;
    loop {
        match cursor {
            Expr::Name(n) => {
                let id = n.id.as_str();
                if saw_column_extract
                    && matches!(
                        known_frames,
                        KnownFrames::Step { locals, .. } if locals.is_series(id)
                    )
                {
                    return None;
                }
                return Some(id);
            }
            Expr::Attribute(a) => match a.attr.as_str() {
                "str" | "dt" | "cat" | "T" => cursor = &a.value,
                _ => return None,
            },
            Expr::Subscript(s) => {
                if let Expr::Attribute(attr) = s.value.as_ref() {
                    if attr.attr.as_str() == "iloc" && s.slice.is_slice_expr() {
                        cursor = &attr.value;
                    } else if attr.attr.as_str() != "loc" {
                        return None;
                    } else {
                        let root = loose_chain_root_name(&attr.value);
                        if is_row_filter_subscript(checker, s, known_frames) {
                            cursor = &attr.value;
                        } else if !saw_column_extract
                            && is_column_loc_slice(checker, s, root, known_frames)
                        {
                            saw_column_extract = true;
                            cursor = &attr.value;
                        } else {
                            return None;
                        }
                    }
                } else if is_row_filter_subscript(checker, s, known_frames)
                    || matches!(
                        s.slice.as_ref(),
                        Expr::List(l) if l.elts.iter().all(Expr::is_string_literal_expr)
                    )
                {
                    cursor = &s.value;
                } else if !saw_column_extract && s.slice.is_string_literal_expr() {
                    saw_column_extract = true;
                    cursor = &s.value;
                } else {
                    return None;
                }
            }
            Expr::Call(c) => {
                let Expr::Attribute(a) = c.func.as_ref() else {
                    return None;
                };
                if is_frame_or_series_preserving_method(a.attr.as_str()) {
                    if a.attr.as_str() == "to_frame" {
                        saw_column_extract = false;
                    }
                    cursor = &a.value;
                } else if is_groupby_reduction_call(a)
                    && let Expr::Call(inner) = a.value.as_ref()
                    && let Expr::Attribute(gb) = inner.func.as_ref()
                {
                    cursor = &gb.value;
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
}

pub(crate) fn receiver_is_provably_dataframe_bare(checker: &Checker<'_>, expr: &Expr) -> bool {
    receiver_is_provably_dataframe(checker, expr, KnownFrames::None)
}

fn receiver_is_provably_dataframe(
    checker: &Checker<'_>,
    expr: &Expr,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    let mut ctx = DfProvenanceCtx::default();
    receiver_is_provably_dataframe_ctx(checker, expr, known_frames, &mut ctx)
}

fn receiver_is_provably_dataframe_ctx(
    checker: &Checker<'_>,
    expr: &Expr,
    known_frames: KnownFrames<'_, '_>,
    ctx: &mut DfProvenanceCtx,
) -> bool {
    match classify_dataframe_chain_ctx(checker, expr, None, known_frames, ctx) {
        ChainProvenance::Proven => true,
        ChainProvenance::RootName(n) => {
            name_is_provably_dataframe_ctx(checker, n, known_frames, ctx)
        }
        ChainProvenance::SelfRef | ChainProvenance::Invalid => false,
    }
}

fn is_safe_untracked_assign_arguments<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    attr_value: &'a Expr,
    arguments: &'a Arguments,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    receiver_is_provably_dataframe(checker, attr_value, known_frames)
        && is_safe_untracked_assign_keywords(
            checker,
            scope,
            pandas_chain_root(checker, attr_value, known_frames),
            arguments,
        )
}

fn is_direct_safe_pandas_value(
    checker: &Checker<'_>,
    expr: &Expr,
    is_tracked: &dyn Fn(&str) -> bool,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    is_module_name(checker, expr)
        || pandas_chain_root(checker, expr, known_frames).is_some_and(is_tracked)
        || chain_roots_at_pandas_constructor(checker, expr)
        || receiver_is_provably_dataframe(checker, expr, known_frames)
        || expr_is_safe_pandas_arithmetic(checker, expr, is_tracked, known_frames)
}

fn expr_is_safe_pandas_arithmetic(
    checker: &Checker<'_>,
    expr: &Expr,
    is_tracked: &dyn Fn(&str) -> bool,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    if !matches!(expr, Expr::BinOp(_) | Expr::UnaryOp(_) | Expr::Compare(_)) {
        return false;
    }
    let mut saw_pandas = false;
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        if is_scalar_literal_expr(cur) {
            continue;
        }
        match cur {
            Expr::BinOp(b) => {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            Expr::UnaryOp(u) => stack.push(&u.operand),
            Expr::Compare(c) => {
                for op in &c.operands {
                    stack.push(op);
                }
            }
            _ => {
                if pandas_chain_root(checker, cur, known_frames).is_some_and(is_tracked)
                    || chain_roots_at_pandas_constructor(checker, cur)
                    || receiver_is_provably_dataframe(checker, cur, known_frames)
                {
                    saw_pandas = true;
                } else {
                    return false;
                }
            }
        }
    }
    saw_pandas
}

fn is_safe_pandas_method_receiver<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    is_tracked: &dyn Fn(&str) -> bool,
    known_frames: KnownFrames<'_, '_>,
) -> bool {
    if is_direct_safe_pandas_value(checker, expr, is_tracked, known_frames) {
        return true;
    }
    expr.is_name_expr()
        && !is_ambiguous_global_star_binding(checker, expr)
        && !has_excessive_bindings(checker, expr)
        && checker.all_assignments_match(expr, |rhs| {
            is_direct_safe_pandas_value(checker, rhs, is_tracked, known_frames)
        })
}

fn is_inplace_method_call(call: &ExprCall, attr: &ruff_python_ast::ExprAttribute) -> bool {
    matches!(attr.attr.as_str(), "pop" | "insert" | "update")
        || has_inplace_or_variadic_kwargs(&call.arguments)
}

fn peel_attr_call_chain<'a>(
    checker: &Checker<'_>,
    outer_call: &'a ExprCall,
    outer_attr: &'a ruff_python_ast::ExprAttribute,
) -> (
    &'a Expr,
    Vec<(&'a ExprCall, &'a ruff_python_ast::ExprAttribute)>,
) {
    let mut chain = vec![(outer_call, outer_attr)];
    let mut cursor: &'a Expr = &outer_attr.value;
    while let Expr::Call(inner) = cursor
        && let Expr::Attribute(inner_attr) = inner.func.as_ref()
        && !is_module_name(checker, &inner_attr.value)
    {
        chain.push((inner, inner_attr));
        cursor = &inner_attr.value;
    }
    (cursor, chain)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChainBaseKind {
    Unsafe,
    StringLiteral,
    DeferredCol,
    SafeExpr,
    ProvablyDf,
    PandasCtor,
    Tracked,
}

impl ChainBaseKind {
    fn is_safe_recv(self) -> bool {
        matches!(
            self,
            Self::DeferredCol
                | Self::SafeExpr
                | Self::ProvablyDf
                | Self::PandasCtor
                | Self::Tracked
        )
    }
}

#[derive(Clone, Copy)]
struct ChainBaseInfo<'a> {
    root: Option<&'a str>,
    kind: ChainBaseKind,
}

impl<'a> ChainBaseInfo<'a> {
    fn classify(
        checker: &Checker<'a>,
        base: &'a Expr,
        is_tracked_base: bool,
        is_tracked_fn: &dyn Fn(&str) -> bool,
        known: KnownFrames<'_, '_>,
    ) -> Self {
        let root = pandas_chain_root(checker, base, known);
        let kind = if is_tracked_base {
            ChainBaseKind::Tracked
        } else if is_pd_col_chain(checker, base) {
            ChainBaseKind::DeferredCol
        } else if chain_roots_at_pandas_constructor(checker, base) {
            ChainBaseKind::PandasCtor
        } else if receiver_is_provably_dataframe(checker, base, known) {
            ChainBaseKind::ProvablyDf
        } else if is_safe_pandas_method_receiver(checker, base, is_tracked_fn, known) {
            ChainBaseKind::SafeExpr
        } else if base.is_string_literal_expr() {
            ChainBaseKind::StringLiteral
        } else {
            ChainBaseKind::Unsafe
        };
        Self { root, kind }
    }

    fn for_pipeline(
        ctx: &PipelineCtx<'a, '_>,
        base: &'a Expr,
        tracked: TrackedNames<'a, '_>,
    ) -> Self {
        let known = KnownFrames::Tracked(tracked);
        let is_tracked_base = pandas_chain_root(ctx.checker, base, known)
            .is_some_and(|r| tracked.contains(r))
            || pipeline_expr_root_name(ctx, base).is_some_and(|r| tracked.contains(r));
        Self::classify(
            ctx.checker,
            base,
            is_tracked_base,
            &|r| tracked.contains(r),
            known,
        )
    }

    fn for_step(
        checker: &Checker<'a>,
        base: &'a Expr,
        is_tracked_fn: &dyn Fn(&str) -> bool,
        known: KnownFrames<'_, '_>,
    ) -> Self {
        let is_tracked_base = pandas_chain_root(checker, base, known).is_some_and(is_tracked_fn);
        Self::classify(checker, base, is_tracked_base, is_tracked_fn, known)
    }

    fn advance_after_method(&mut self, method: &str) {
        if self.kind == ChainBaseKind::DeferredCol {
            if !is_deferred_col_method(method) {
                self.kind = ChainBaseKind::Unsafe;
            }
            return;
        }
        if self.kind == ChainBaseKind::StringLiteral
            || matches!(
                method,
                "to_numpy"
                    | "to_dict"
                    | "to_list"
                    | "tolist"
                    | "to_records"
                    | "sum"
                    | "mean"
                    | "std"
                    | "var"
                    | "min"
                    | "max"
                    | "median"
            )
        {
            self.kind = ChainBaseKind::Unsafe;
        } else if self.kind == ChainBaseKind::ProvablyDf
            && matches!(method, "isna" | "notna" | "isin")
        {
            self.kind = ChainBaseKind::SafeExpr;
        }
    }
}

fn link_args_take_tracked(arguments: &Arguments, is_tracked: &dyn Fn(&str) -> bool) -> bool {
    arguments
        .args
        .iter()
        .chain(arguments.keywords.iter().map(|kw| &kw.value))
        .any(|arg| expr_contains_tracked_name(arg, is_tracked))
}

fn is_safe_pipeline_chain_link<'a>(
    ctx: &PipelineCtx<'a, '_>,
    call: &'a ExprCall,
    attr: &'a ruff_python_ast::ExprAttribute,
    tracked: TrackedNames<'a, '_>,
    base: &mut ChainBaseInfo<'a>,
) -> bool {
    let method = attr.attr.as_str();
    let known = KnownFrames::Tracked(tracked);
    let is_deferred_col = base.kind == ChainBaseKind::DeferredCol && is_deferred_col_method(method);
    if (!is_deferred_col && helper_object_call_suspicious(ctx.checker, attr, &call.arguments))
        || call_consumes_unproven_iterable_known(ctx.checker, ctx.func_scope, call, known)
    {
        return false;
    }
    let skip_tracked_arg_check = method == "pipe"
        || is_deferred_col
        || (method == "join" && base.kind == ChainBaseKind::StringLiteral)
        || base.kind == ChainBaseKind::Tracked
        || (method == "assign" && base.kind == ChainBaseKind::PandasCtor);
    if !skip_tracked_arg_check && link_args_take_tracked(&call.arguments, &|r| tracked.contains(r))
    {
        return false;
    }
    let ok = match method {
        "pipe" => {
            lists_every_argument(&call.arguments)
                && matches!(
                    call.arguments.args.first(),
                    Some(Expr::Name(fn_name))
                        if !is_step_shadowed(ctx.checker, ctx.func_scope, fn_name)
                            && ctx
                                .steps
                                .get(fn_name.id.as_str())
                                .is_some_and(|summary| !summary.unknown_columns)
                )
        }
        "assign" => {
            if matches!(
                base.kind,
                ChainBaseKind::Tracked | ChainBaseKind::PandasCtor
            ) {
                is_safe_assign_arguments(ctx.checker, ctx.func_scope, &call.arguments, known)
            } else {
                base.kind == ChainBaseKind::ProvablyDf
                    && is_safe_untracked_assign_keywords(
                        ctx.checker,
                        ctx.func_scope,
                        base.root,
                        &call.arguments,
                    )
            }
        }
        "isin" => base.kind.is_safe_recv(),
        "join" if base.kind == ChainBaseKind::StringLiteral => true,
        "join" => {
            base.kind == ChainBaseKind::Tracked
                && call.arguments.find_argument_value("other", 0).is_some()
        }
        "merge" => {
            base.kind == ChainBaseKind::Tracked
                && call.arguments.find_argument_value("right", 0).is_some()
        }
        "sort_values" | "sort_index" => {
            call.arguments
                .find_keyword("key")
                .is_none_or(|kw| kw.value.is_none_literal_expr())
                && base.kind.is_safe_recv()
        }
        "query" => is_safe_query_arguments(&call.arguments) && base.kind.is_safe_recv(),
        "copy" | "drop" | "reset_index" | "set_index" | "head" | "tail" | "fillna" | "dropna"
        | "astype" | "to_numpy" | "to_dict" | "to_list" | "tolist" | "to_records" | "to_frame"
        | "sum" | "mean" | "std" | "var" | "min" | "max" | "median" | "abs" | "round" | "isna"
        | "notna" => base.kind.is_safe_recv(),
        _ if is_deferred_col => true,
        _ => false,
    };
    if ok {
        base.advance_after_method(method);
    }
    ok
}

fn is_safe_untracked_assign_keywords<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    receiver_root: Option<&str>,
    arguments: &'a Arguments,
) -> bool {
    struct NameGuard<'a, 'b> {
        checker: &'b Checker<'a>,
        scope: Option<ScopeId>,
        receiver_root: Option<&'b str>,
        unsafe_name: bool,
    }
    impl<'a> Visitor<'a> for NameGuard<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.unsafe_name {
                return;
            }
            if let Expr::Call(c) = expr
                && matches!(c.func.as_ref(), Expr::Attribute(a) if a.attr.as_str() == "assign")
            {
                return;
            }
            if let Expr::Name(n) = expr
                && !(Some(n.id.as_str()) == self.receiver_root
                    || is_unshadowed_builtin(self.checker, n, self.scope)
                    || (is_module_name(self.checker, expr)
                        && (self
                            .checker
                            .resolves_unambiguously_to_module(expr, "pandas")
                            || self.checker.resolves_unambiguously_to_module(expr, "numpy"))))
            {
                self.unsafe_name = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    if !is_safe_assign_arguments(
        checker,
        scope,
        arguments,
        receiver_root.map_or(KnownFrames::None, KnownFrames::Single),
    ) {
        return false;
    }
    arguments.keywords.iter().all(|kw| {
        let mut guard = NameGuard {
            checker,
            scope,
            receiver_root,
            unsafe_name: false,
        };
        guard.visit_expr(&kw.value);
        !guard.unsafe_name
    })
}

struct StepLinkCtx<'a, 'b> {
    checker: &'b Checker<'a>,
    scope: Option<ScopeId>,
    frame_name: Option<&'b str>,
    is_tracked: &'b dyn Fn(&str) -> bool,
    known: KnownFrames<'a, 'b>,
}

fn is_safe_step_chain_link<'a>(
    ctx: &StepLinkCtx<'a, '_>,
    call: &'a ExprCall,
    attr: &'a ruff_python_ast::ExprAttribute,
    base: &mut ChainBaseInfo<'a>,
) -> bool {
    let method = attr.attr.as_str();
    let is_deferred_col = base.kind == ChainBaseKind::DeferredCol && is_deferred_col_method(method);
    if (!is_deferred_col && helper_object_call_suspicious(ctx.checker, attr, &call.arguments))
        || call_consumes_unproven_iterable_known(ctx.checker, ctx.scope, call, ctx.known)
    {
        return false;
    }
    let skip_tracked_arg_check = method == "pipe"
        || is_deferred_col
        || (method == "join" && base.kind == ChainBaseKind::StringLiteral)
        || base.kind == ChainBaseKind::Tracked
        || (method == "assign" && base.kind == ChainBaseKind::PandasCtor);
    if !skip_tracked_arg_check && link_args_take_tracked(&call.arguments, ctx.is_tracked) {
        return false;
    }
    let ok = match method {
        "assign" => {
            if matches!(
                base.kind,
                ChainBaseKind::Tracked | ChainBaseKind::PandasCtor
            ) {
                is_safe_assign_arguments(ctx.checker, ctx.scope, &call.arguments, ctx.known)
            } else {
                base.kind == ChainBaseKind::ProvablyDf
                    && is_safe_untracked_assign_keywords(
                        ctx.checker,
                        ctx.scope,
                        base.root,
                        &call.arguments,
                    )
            }
        }
        "isin" => base.kind.is_safe_recv(),
        "join" if base.kind == ChainBaseKind::StringLiteral => true,
        "join" => {
            (ctx.frame_name.is_some() && base.root == ctx.frame_name
                || base.kind == ChainBaseKind::Tracked)
                && call.arguments.find_argument_value("other", 0).is_some()
        }
        "sort_values" | "sort_index" => {
            call.arguments
                .find_keyword("key")
                .is_none_or(|kw| kw.value.is_none_literal_expr())
                && base.kind.is_safe_recv()
        }
        "query" => is_safe_query_arguments(&call.arguments) && base.kind.is_safe_recv(),
        "copy" | "head" | "tail" | "fillna" | "dropna" | "astype" | "sum" | "mean" | "std"
        | "var" | "min" | "max" | "median" | "abs" | "round" | "clip" | "isna" | "notna" => {
            base.kind.is_safe_recv()
        }
        _ if is_deferred_col => true,
        _ => false,
    };
    if ok {
        base.advance_after_method(method);
    }
    ok
}

fn is_safe_pipeline_call<'a>(
    ctx: &PipelineCtx<'a, '_>,
    call: &'a ExprCall,
    tracked: TrackedNames<'a, '_>,
) -> bool {
    let known = KnownFrames::Tracked(tracked);
    match call.func.as_ref() {
        Expr::Name(n) => {
            if lists_every_argument(&call.arguments)
                && !is_step_shadowed(ctx.checker, ctx.func_scope, n)
                && ctx
                    .steps
                    .get(n.id.as_str())
                    .is_some_and(|summary| !summary.unknown_columns)
            {
                return true;
            }
            if is_direct_pandas_constructor_or_col(ctx.checker, &call.func) {
                return !has_inplace_or_variadic_kwargs(&call.arguments)
                    && !call_consumes_unproven_iterable_known(
                        ctx.checker,
                        ctx.func_scope,
                        call,
                        known,
                    );
            }
            is_safe_builtin_call(ctx.checker, ctx.func_scope, n, &call.arguments)
        }
        Expr::Attribute(attr) => is_safe_pipeline_attr_call(ctx, call, attr, tracked, known),
        _ => false,
    }
}

fn is_safe_pipeline_attr_call<'a>(
    ctx: &PipelineCtx<'a, '_>,
    call: &'a ExprCall,
    attr: &'a ruff_python_ast::ExprAttribute,
    tracked: TrackedNames<'a, '_>,
    known: KnownFrames<'a, '_>,
) -> bool {
    let is_deferred_col =
        is_deferred_col_method(attr.attr.as_str()) && is_pd_col_chain(ctx.checker, &attr.value);
    if is_non_pandas_numpy_module(ctx.checker, &attr.value)
        || has_inplace_or_variadic_kwargs(&call.arguments)
        || (!is_deferred_col && helper_object_call_suspicious(ctx.checker, attr, &call.arguments))
        || call_consumes_unproven_iterable_known(ctx.checker, ctx.func_scope, call, known)
        || (!is_deferred_col
            && helper_method_takes_tracked_arg(ctx.checker, attr, &call.arguments, known, |name| {
                tracked.contains(name)
            }))
    {
        return false;
    }
    if is_deferred_col {
        return true;
    }
    match attr.attr.as_str() {
        "pipe" => {
            lists_every_argument(&call.arguments)
                && matches!(
                    call.arguments.args.first(),
                    Some(Expr::Name(fn_name))
                        if !is_step_shadowed(ctx.checker, ctx.func_scope, fn_name)
                            && ctx
                                .steps
                                .get(fn_name.id.as_str())
                                .is_some_and(|summary| !summary.unknown_columns)
                )
        }
        "assign" => {
            if pandas_chain_root(ctx.checker, &attr.value, known)
                .is_some_and(|r| tracked.contains(r))
                || chain_roots_at_pandas_constructor(ctx.checker, &attr.value)
            {
                is_safe_assign_arguments(ctx.checker, ctx.func_scope, &call.arguments, known)
            } else {
                is_safe_untracked_assign_arguments(
                    ctx.checker,
                    ctx.func_scope,
                    &attr.value,
                    &call.arguments,
                    known,
                )
            }
        }
        "isin" => is_safe_pandas_method_receiver(
            ctx.checker,
            &attr.value,
            &|r| tracked.contains(r),
            known,
        ),
        "join" if attr.value.is_string_literal_expr() => true,
        "join" => {
            pandas_chain_root(ctx.checker, &attr.value, known).is_some_and(|r| tracked.contains(r))
                && call.arguments.find_argument_value("other", 0).is_some()
        }
        "merge" => {
            pandas_chain_root(ctx.checker, &attr.value, known).is_some_and(|r| tracked.contains(r))
                && call.arguments.find_argument_value("right", 0).is_some()
        }
        "DataFrame" | "Series" | "col" => {
            is_module_name(ctx.checker, &attr.value)
                && ctx
                    .checker
                    .resolves_unambiguously_to_module(&attr.value, "pandas")
        }
        "sort_values" | "sort_index" => {
            call.arguments
                .find_keyword("key")
                .is_none_or(|kw| kw.value.is_none_literal_expr())
                && (is_safe_pandas_method_receiver(
                    ctx.checker,
                    &attr.value,
                    &|r| tracked.contains(r),
                    known,
                ) || pipeline_expr_root_name(ctx, &attr.value)
                    .is_some_and(|r| tracked.contains(r)))
        }
        "query" => {
            is_safe_query_arguments(&call.arguments)
                && (is_safe_pandas_method_receiver(
                    ctx.checker,
                    &attr.value,
                    &|r| tracked.contains(r),
                    known,
                ) || pipeline_expr_root_name(ctx, &attr.value)
                    .is_some_and(|r| tracked.contains(r)))
        }
        "copy" | "drop" | "reset_index" | "set_index" | "head" | "tail" | "fillna" | "dropna"
        | "astype" | "to_numpy" | "to_dict" | "to_list" | "tolist" | "to_records" | "to_frame"
        | "sum" | "mean" | "std" | "var" | "min" | "max" | "median" | "abs" | "round" | "isna"
        | "notna" => {
            is_safe_pandas_method_receiver(
                ctx.checker,
                &attr.value,
                &|r| tracked.contains(r),
                known,
            ) || pipeline_expr_root_name(ctx, &attr.value).is_some_and(|r| tracked.contains(r))
        }
        _ => false,
    }
}

fn is_direct_pandas_constructor_or_col(checker: &Checker<'_>, func: &Expr) -> bool {
    is_pandas_function(checker, func, "DataFrame")
        || is_pandas_function(checker, func, "Series")
        || is_pandas_function(checker, func, "col")
}

fn is_unique_module_step(checker: &Checker<'_>, name: &str) -> bool {
    let semantic = checker.semantic();
    if semantic.scopes[ScopeId::global()].uses_star_imports()
        || checker.externally_rebound(ScopeId::global(), name)
    {
        return false;
    }
    let mut def_count = 0usize;
    for bid in semantic.scopes[ScopeId::global()].get_all(name) {
        let binding = semantic.binding(bid);
        if matches!(binding.kind, BindingKind::Annotation) {
            continue;
        }
        if semantic.rebinding_scopes(bid).is_some() {
            return false;
        }
        def_count += 1;
        if def_count > 1 {
            return false;
        }
    }
    def_count == 1
}

fn collect_same_module_steps<'a>(
    checker: &Checker<'a>,
    body: &'a [Stmt],
) -> FxHashMap<&'a str, StepSummary<'a>> {
    let mut steps = FxHashMap::default();
    let mut checked_names: FxHashSet<&'a str> = FxHashSet::default();
    for stmt in body {
        let Stmt::FunctionDef(func) = stmt else {
            continue;
        };
        if func.is_async || !func.decorator_list.is_empty() {
            continue;
        }
        if !checked_names.insert(func.name.as_str()) {
            continue;
        }
        if !is_unique_module_step(checker, func.name.as_str()) {
            continue;
        }
        let Some(first_param) = func
            .parameters
            .posonlyargs
            .first()
            .or_else(|| func.parameters.args.first())
        else {
            continue;
        };
        let param_name = first_param.parameter.name.as_str();
        let scope_id = checker.scope_id_for_range(func.range());
        let summary = if let Some(sid) = scope_id {
            checker.with_eval_scope(sid, || {
                summarize_step_function(checker, func, param_name, Some(sid))
            })
        } else {
            summarize_step_function(checker, func, param_name, None)
        };
        steps.insert(func.name.as_str(), summary);
    }
    steps
}

#[derive(Clone, Default)]
struct LocalFrameData<'a> {
    parent: Option<Rc<Self>>,
    depth: u8,
    cols: Vec<(&'a str, TextRange)>,
    col_idx: Option<FxHashMap<&'a str, usize>>,
}

impl<'a> LocalFrameData<'a> {
    fn from_cols(cols: Vec<(&'a str, TextRange)>) -> Self {
        Self {
            parent: None,
            depth: 0,
            cols,
            col_idx: None,
        }
    }

    fn upsert_local(&mut self, col: &'a str, site: TextRange) {
        if self.col_idx.is_none() && self.cols.len() >= 16 {
            let mut map =
                FxHashMap::with_capacity_and_hasher(self.cols.len() + 1, rustc_hash::FxBuildHasher);
            for (i, &(c, _)) in self.cols.iter().enumerate() {
                map.insert(c, i);
            }
            self.col_idx = Some(map);
        }
        if let Some(map) = self.col_idx.as_mut() {
            if let Some(&i) = map.get(col) {
                self.cols[i].1 = site;
            } else {
                map.insert(col, self.cols.len());
                self.cols.push((col, site));
            }
        } else if let Some(existing) = self.cols.iter_mut().find(|(c, _)| *c == col) {
            existing.1 = site;
        } else {
            self.cols.push((col, site));
        }
    }

    fn flatten(&self) -> Self {
        let mut chain = Vec::new();
        let mut cur = Some(self);
        while let Some(node) = cur {
            chain.push(node);
            cur = node.parent.as_deref();
        }
        let mut flat = Self::default();
        for node in chain.into_iter().rev() {
            for &(col, site) in &node.cols {
                flat.upsert_local(col, site);
            }
        }
        flat
    }

    fn compact_if_deep(rc: &mut Rc<Self>) {
        if rc.depth >= MAX_SNAPSHOT_DEPTH {
            *rc = Rc::new(rc.flatten());
        }
    }

    fn fork_for_mutation(rc: &mut Rc<Self>) -> &mut Self {
        if Rc::strong_count(rc) > 1 {
            if rc.depth >= MAX_SNAPSHOT_DEPTH {
                *rc = Rc::new(rc.flatten());
            } else {
                let parent = Rc::clone(rc);
                let depth = parent.depth + 1;
                *rc = Rc::new(Self {
                    parent: Some(parent),
                    depth,
                    cols: Vec::new(),
                    col_idx: None,
                });
            }
        }
        Rc::make_mut(rc)
    }

    fn upsert(rc: &mut Rc<Self>, col: &'a str, site: TextRange) {
        Self::fork_for_mutation(rc).upsert_local(col, site);
    }

    fn for_each_col(&self, mut f: impl FnMut(&'a str, TextRange)) {
        if self.parent.is_none() {
            for &(col, site) in &self.cols {
                f(col, site);
            }
            return;
        }
        for (col, site) in self.flatten().cols {
            f(col, site);
        }
    }
}

#[derive(Clone)]
struct LocalFrame<'a> {
    data: Rc<LocalFrameData<'a>>,
    is_series: bool,
}

struct LocalFrameSlot<'a> {
    frame: LocalFrame<'a>,
    refs: usize,
}

#[derive(Default)]
struct LocalFrameStore<'a> {
    slots: Vec<Option<LocalFrameSlot<'a>>>,
    by_name: FxHashMap<&'a str, usize>,
}

impl<'a> LocalFrameStore<'a> {
    fn clear(&mut self) {
        self.slots.clear();
        self.by_name.clear();
    }

    fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    fn contains_key(&self, name: &str) -> bool {
        self.by_name
            .get(name)
            .and_then(|&slot| self.slots.get(slot))
            .is_some_and(Option::is_some)
    }

    fn is_dataframe(&self, name: &str) -> bool {
        self.get(name).is_some_and(|frame| !frame.is_series)
    }

    fn is_series(&self, name: &str) -> bool {
        self.get(name).is_some_and(|frame| frame.is_series)
    }

    fn get(&self, name: &str) -> Option<&LocalFrame<'a>> {
        let &slot = self.by_name.get(name)?;
        self.slots.get(slot)?.as_ref().map(|s| &s.frame)
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut LocalFrame<'a>> {
        let &slot = self.by_name.get(name)?;
        self.slots.get_mut(slot)?.as_mut().map(|s| &mut s.frame)
    }

    fn dec_slot(&mut self, slot: usize) {
        if let Some(entry) = self.slots.get_mut(slot)
            && let Some(s) = entry.as_mut()
        {
            s.refs = s.refs.saturating_sub(1);
            if s.refs == 0 {
                *entry = None;
            }
        }
    }

    fn remove_name(&mut self, name: &str) {
        if let Some(slot) = self.by_name.remove(name) {
            self.dec_slot(slot);
        }
    }

    fn invalidate_slot(&mut self, name: &str) {
        if let Some(slot) = self.by_name.remove(name)
            && let Some(entry) = self.slots.get_mut(slot)
        {
            *entry = None;
        }
    }

    fn insert_new(&mut self, name: &'a str, frame: LocalFrame<'a>) {
        if let Some(old_slot) = self.by_name.remove(name) {
            self.dec_slot(old_slot);
        }
        let slot = self.slots.len();
        self.slots.push(Some(LocalFrameSlot { frame, refs: 1 }));
        self.by_name.insert(name, slot);
    }

    fn alias(&mut self, target: &'a str, source: &str) -> bool {
        let Some(&src_slot) = self.by_name.get(source) else {
            return false;
        };
        if self.slots.get(src_slot).and_then(Option::as_ref).is_none() {
            return false;
        }
        if target == source {
            return true;
        }
        if let Some(old_slot) = self.by_name.remove(target) {
            if old_slot == src_slot {
                self.by_name.insert(target, src_slot);
                return true;
            }
            self.dec_slot(old_slot);
        }
        if let Some(Some(s)) = self.slots.get_mut(src_slot) {
            s.refs += 1;
            self.by_name.insert(target, src_slot);
            return true;
        }
        false
    }

    fn take_or_clone(&mut self, name: &str, can_move: bool) -> Option<LocalFrame<'a>> {
        if can_move {
            let slot = self.by_name.remove(name)?;
            let entry = self.slots.get_mut(slot)?;
            let s = entry.as_mut()?;
            s.refs = s.refs.saturating_sub(1);
            if s.refs == 0 {
                return entry.take().map(|s| s.frame);
            }
            LocalFrameData::compact_if_deep(&mut s.frame.data);
            return Some(s.frame.clone());
        }
        let &slot = self.by_name.get(name)?;
        let s = self.slots.get_mut(slot)?.as_mut()?;
        LocalFrameData::compact_if_deep(&mut s.frame.data);
        Some(s.frame.clone())
    }
}

#[derive(Clone, Default)]
struct FrameCols<'a> {
    parent: Option<Rc<Self>>,
    depth: u8,
    frame_joined_unknown: bool,
    added_assign: Vec<&'a str>,
    added_assign_set: FxHashSet<&'a str>,
    added_join: Vec<(&'a str, TextRange)>,
    added_join_set: FxHashSet<&'a str>,
    unknown_columns: bool,
}

impl<'a> FrameCols<'a> {
    fn has_local_added(&self, col: &str) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.added_assign_set.contains(col) || node.added_join_set.contains(col) {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn has_assign_col(&self, col: &str) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.added_assign_set.contains(col) {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn has_join_col(&self, col: &str) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.added_join_set.contains(col) {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn is_joined_unknown(&self) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.frame_joined_unknown {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn is_unknown_columns(&self) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.unknown_columns {
                return true;
            }
            cur = node.parent.as_deref();
        }
        false
    }

    fn record_assign_col(&mut self, col: &'a str) {
        if self.added_assign_set.insert(col) {
            self.added_assign.push(col);
        }
    }

    fn record_join_col(&mut self, col: &'a str, site: TextRange) {
        if self.added_join_set.insert(col) {
            self.added_join.push((col, site));
        }
    }

    fn flatten(&self) -> Self {
        let mut chain = Vec::new();
        let mut cur = Some(self);
        while let Some(node) = cur {
            chain.push(node);
            cur = node.parent.as_deref();
        }
        let mut flat = Self::default();
        for node in chain.into_iter().rev() {
            flat.unknown_columns |= node.unknown_columns;
            flat.frame_joined_unknown |= node.frame_joined_unknown;
            for &col in &node.added_assign {
                flat.record_assign_col(col);
            }
            for &(col, site) in &node.added_join {
                flat.record_join_col(col, site);
            }
        }
        flat
    }

    fn compact_if_deep(rc: &mut Rc<Self>) {
        if rc.depth >= MAX_SNAPSHOT_DEPTH {
            *rc = Rc::new(rc.flatten());
        }
    }

    fn fork_for_mutation(rc: &mut Rc<Self>) -> &mut Self {
        if Rc::strong_count(rc) > 1 {
            if rc.depth >= MAX_SNAPSHOT_DEPTH {
                *rc = Rc::new(rc.flatten());
            } else {
                let parent = Rc::clone(rc);
                let depth = parent.depth + 1;
                *rc = Rc::new(Self {
                    parent: Some(parent),
                    depth,
                    ..Self::default()
                });
            }
        }
        Rc::make_mut(rc)
    }

    fn mark_unknown(rc: &mut Rc<Self>) {
        if !rc.is_unknown_columns() {
            Self::fork_for_mutation(rc).unknown_columns = true;
        }
    }

    fn mark_joined_unknown(rc: &mut Rc<Self>) {
        if !rc.is_joined_unknown() {
            Self::fork_for_mutation(rc).frame_joined_unknown = true;
        }
    }

    fn add_assign_col(rc: &mut Rc<Self>, col: &'a str) {
        if !rc.has_assign_col(col) {
            Self::fork_for_mutation(rc).record_assign_col(col);
        }
    }

    fn add_join_col(rc: &mut Rc<Self>, col: &'a str, site: TextRange) {
        if !rc.has_join_col(col) {
            Self::fork_for_mutation(rc).record_join_col(col, site);
        }
    }
}

#[derive(Default)]
struct TempChainState<'a> {
    root: Option<&'a str>,
    added: FxHashSet<&'a str>,
    joined: bool,
}

const MAX_STEP_SCAN_DEPTH: u16 = 512;

struct StepSummaryBuilder<'a> {
    frame_name: &'a str,
    step_scope: Option<ScopeId>,
    reads: Vec<&'a str>,
    read_set: FxHashSet<&'a str>,
    temp_chain: TempChainState<'a>,
    frame_cols: Rc<FrameCols<'a>>,
    local_frames: LocalFrameStore<'a>,
    derived_frames: FxHashMap<&'a str, Rc<FrameCols<'a>>>,
    mutates_frame_inplace: bool,
    scan_depth: u16,
}

impl<'a> StepSummaryBuilder<'a> {
    fn new(frame_name: &'a str, step_scope: Option<ScopeId>) -> Self {
        Self {
            frame_name,
            step_scope,
            reads: Vec::new(),
            read_set: FxHashSet::default(),
            temp_chain: TempChainState::default(),
            frame_cols: Rc::default(),
            local_frames: LocalFrameStore::default(),
            derived_frames: FxHashMap::default(),
            mutates_frame_inplace: false,
            scan_depth: 0,
        }
    }

    fn known_frames(&self, extra: Option<&'a str>) -> KnownFrames<'a, '_> {
        KnownFrames::Step {
            frame: self.frame_name,
            extra,
            derived: &self.derived_frames,
            locals: &self.local_frames,
        }
    }

    fn mark_unknown_columns(&mut self) {
        FrameCols::mark_unknown(&mut self.frame_cols);
    }

    fn invalidate_all(&mut self) {
        self.mark_unknown_columns();
        self.local_frames.clear();
        self.derived_frames.clear();
    }

    fn invalidate_name(&mut self, name: &str) {
        if name == self.frame_name {
            self.mark_unknown_columns();
        }
        self.local_frames.remove_name(name);
        self.derived_frames.remove(name);
    }

    fn is_tracked_step_name(&self, name: &str) -> bool {
        name == self.frame_name
            || self.local_frames.contains_key(name)
            || self.derived_frames.contains_key(name)
    }

    fn frame_or_derived_name(&self, expr: &'a Expr) -> Option<&'a str> {
        let Expr::Name(n) = expr else {
            return None;
        };
        let id = n.id.as_str();
        (id == self.frame_name || self.derived_frames.contains_key(id)).then_some(id)
    }

    fn chain_roots_at_frame_or_derived(&self, expr: &'a Expr) -> Option<&'a str> {
        let mut cursor = expr;
        loop {
            if let Some(root) = self.frame_or_derived_name(cursor) {
                return Some(root);
            }
            match cursor {
                Expr::Call(call) => {
                    let Expr::Attribute(attr) = call.func.as_ref() else {
                        return None;
                    };
                    cursor = &attr.value;
                }
                Expr::Subscript(sub) => {
                    cursor = match sub.value.as_ref() {
                        Expr::Attribute(attr) if attr.attr.as_str() == "loc" => &attr.value,
                        other => other,
                    };
                }
                Expr::Attribute(attr) if attr.attr.as_str() == "loc" => {
                    cursor = &attr.value;
                }
                _ => return None,
            }
        }
    }

    fn root_has_local_or_unknown(&self, root: &str, col: &str) -> bool {
        if root == self.frame_name {
            self.frame_cols.is_unknown_columns()
                || self.frame_cols.is_joined_unknown()
                || self.frame_cols.has_local_added(col)
        } else if let Some(derived) = self.derived_frames.get(root) {
            derived.is_unknown_columns()
                || derived.is_joined_unknown()
                || derived.has_local_added(col)
        } else {
            true
        }
    }

    fn record_read_on(&mut self, root: &str, col: &'a str) {
        if !self.root_has_local_or_unknown(root, col) && self.read_set.insert(col) {
            self.reads.push(col);
        }
    }

    fn record_deferred_col_read(&mut self, col: &'a str) {
        let root = self.temp_chain.root.unwrap_or(self.frame_name);
        if !self.temp_chain.joined
            && !self.temp_chain.added.contains(col)
            && !self.root_has_local_or_unknown(root, col)
            && self.read_set.insert(col)
        {
            self.reads.push(col);
        }
    }

    /// Reset-by-default mutation check for step bodies: any unknown call (including closures or
    /// calls on frame aliases like `other = frame; strip(other)`) or in-place mutation invalidates
    /// tracked columns.
    fn check_expr_mutations(&mut self, checker: &Checker<'a>, expr: &'a Expr) {
        let mut scan = StepMutationScan {
            builder: self,
            checker,
            depth: 0,
        };
        scan.visit_expr(expr);
    }

    fn check_target_subexpr_mutations(&mut self, checker: &Checker<'a>, target: &'a Expr) {
        match target {
            Expr::Subscript(sub) => {
                if slice_may_invoke_callable(checker, self.step_scope, &sub.slice) {
                    self.invalidate_all();
                    return;
                }
                self.check_expr_mutations(checker, &sub.value);
                self.check_expr_mutations(checker, &sub.slice);
            }
            Expr::Attribute(attr) => {
                self.check_expr_mutations(checker, &attr.value);
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    self.check_target_subexpr_mutations(checker, elt);
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    self.check_target_subexpr_mutations(checker, elt);
                }
            }
            Expr::Starred(s) => self.check_target_subexpr_mutations(checker, &s.value),
            _ => {}
        }
    }

    fn scan_target_reads(&mut self, checker: &Checker<'a>, target: &'a Expr) {
        match target {
            Expr::Subscript(sub) => {
                if self.frame_or_derived_name(&sub.value).is_some() {
                    if !sub.slice.is_string_literal_expr() {
                        let _ = self.scan_unconditional_reads(checker, &sub.slice, true);
                    }
                    return;
                }
                if let Expr::Attribute(attr) = sub.value.as_ref()
                    && attr.attr.as_str() == "loc"
                    && self.frame_or_derived_name(&attr.value).is_some()
                    && let Expr::Tuple(tuple) = sub.slice.as_ref()
                    && let [rows, cols] = tuple.elts.as_slice()
                {
                    let _ = self.scan_unconditional_reads(checker, rows, true);
                    if !cols.is_string_literal_expr()
                        && !matches!(cols, Expr::List(l) if l.elts.iter().all(Expr::is_string_literal_expr))
                    {
                        let _ = self.scan_unconditional_reads(checker, cols, true);
                    }
                    return;
                }
                let _ = self.scan_unconditional_reads(checker, &sub.value, false);
                let slice_ctx = self.chain_roots_at_frame_or_derived(&sub.value).is_some();
                let _ = self.scan_unconditional_reads(checker, &sub.slice, slice_ctx);
            }
            Expr::Attribute(attr) => {
                let _ = self.scan_unconditional_reads(checker, &attr.value, false);
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    self.scan_target_reads(checker, elt);
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    self.scan_target_reads(checker, elt);
                }
            }
            Expr::Starred(s) => self.scan_target_reads(checker, &s.value),
            _ => {}
        }
    }

    fn scan_unconditional_reads(
        &mut self,
        checker: &Checker<'a>,
        expr: &'a Expr,
        in_frame_context: bool,
    ) -> bool {
        if self.scan_depth >= MAX_STEP_SCAN_DEPTH {
            self.mark_unknown_columns();
            return false;
        }
        self.scan_depth += 1;
        let result = self.scan_unconditional_reads_inner(checker, expr, in_frame_context);
        self.scan_depth -= 1;
        result
    }

    fn scan_unconditional_reads_inner(
        &mut self,
        checker: &Checker<'a>,
        expr: &'a Expr,
        in_frame_context: bool,
    ) -> bool {
        match expr {
            Expr::Lambda(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_) => false,
            Expr::If(ternary) => {
                self.scan_unconditional_reads(checker, &ternary.test, in_frame_context)
            }
            Expr::BoolOp(bool_op) => bool_op.values.first().is_some_and(|first| {
                self.scan_unconditional_reads(checker, first, in_frame_context)
            }),
            Expr::Subscript(sub) => self.scan_subscript_read(checker, sub, in_frame_context),
            Expr::Call(call) => self.scan_call_read(checker, call, in_frame_context),
            Expr::BinOp(b) => {
                let mut stack: Vec<(&'a Expr, bool)> = Vec::new();
                let frame_name = self.frame_name;
                let push_binop = |stack: &mut Vec<(&'a Expr, bool)>,
                                  binop: &'a ruff_python_ast::ExprBinOp,
                                  ctx: bool| {
                    let is_string_mod = binop.op == Operator::Mod
                        && !is_arithmetic_mod_lhs(checker, &binop.left, frame_name);
                    stack.push((&binop.right, ctx && !is_string_mod));
                    stack.push((&binop.left, ctx));
                };
                push_binop(&mut stack, b, in_frame_context);
                let mut saw_col = false;
                while let Some((cur, ctx)) = stack.pop() {
                    if let Expr::BinOp(inner) = cur {
                        push_binop(&mut stack, inner, ctx);
                    } else {
                        saw_col |= self.scan_unconditional_reads(checker, cur, ctx);
                    }
                }
                saw_col
            }
            Expr::UnaryOp(u) => {
                let mut cur: &'a Expr = &u.operand;
                while let Expr::UnaryOp(inner) = cur {
                    cur = &inner.operand;
                }
                self.scan_unconditional_reads(checker, cur, in_frame_context)
            }
            Expr::Compare(c) => {
                // Identity/membership comparisons (`pd.col("cost") is None`, `pd.col("cost") in ()`)
                // never evaluate the deferred column expression.
                let cmp_ctx = in_frame_context
                    && !c.ops.iter().any(|op| {
                        matches!(op, CmpOp::Is | CmpOp::IsNot | CmpOp::In | CmpOp::NotIn)
                    });
                let mut saw_col = false;
                for operand in c.operands.iter().take(2) {
                    saw_col |= self.scan_unconditional_reads(checker, operand, cmp_ctx);
                }
                saw_col
            }
            Expr::Attribute(a) => {
                self.scan_unconditional_reads(checker, &a.value, in_frame_context)
            }
            Expr::List(l) => {
                // Pandas does not evaluate `pd.col(...)` inside literal containers or formatted strings.
                for elt in &l.elts {
                    let _ = self.scan_unconditional_reads(checker, elt, false);
                }
                false
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    let _ = self.scan_unconditional_reads(checker, elt, false);
                }
                false
            }
            Expr::Set(s) => {
                for elt in &s.elts {
                    let _ = self.scan_unconditional_reads(checker, elt, false);
                }
                false
            }
            Expr::Dict(d) => {
                for item in &d.items {
                    if let Some(key) = &item.key {
                        let _ = self.scan_unconditional_reads(checker, key, false);
                    }
                    let _ = self.scan_unconditional_reads(checker, &item.value, false);
                }
                false
            }
            Expr::Starred(s) => {
                let _ = self.scan_unconditional_reads(checker, &s.value, false);
                false
            }
            Expr::Named(n) => self.scan_unconditional_reads(checker, &n.value, in_frame_context),
            Expr::FString(fstr) => {
                for part in fstr.value.f_strings() {
                    self.scan_interpolated_reads(checker, &part.elements, false);
                }
                false
            }
            Expr::TString(tstr) => {
                for part in &tstr.value {
                    self.scan_interpolated_reads(checker, &part.elements, false);
                }
                false
            }
            Expr::Slice(s) => {
                let mut saw_col = false;
                for bound in [&s.lower, &s.upper, &s.step].into_iter().flatten() {
                    saw_col |= self.scan_unconditional_reads(checker, bound, in_frame_context);
                }
                saw_col
            }
            _ => false,
        }
    }

    fn scan_interpolated_reads(
        &mut self,
        checker: &Checker<'a>,
        elements: &'a ruff_python_ast::InterpolatedStringElements,
        in_frame_context: bool,
    ) {
        for interp in elements.interpolations() {
            let _ = self.scan_unconditional_reads(checker, &interp.expression, in_frame_context);
            if let Some(spec) = &interp.format_spec {
                self.scan_interpolated_reads(checker, &spec.elements, in_frame_context);
            }
        }
    }

    fn scan_subscript_read(
        &mut self,
        checker: &Checker<'a>,
        sub: &'a ExprSubscript,
        in_frame_context: bool,
    ) -> bool {
        if let Some(root) = self.frame_or_derived_name(&sub.value) {
            match sub.slice.as_ref() {
                Expr::StringLiteral(s) => {
                    self.record_read_on(root, s.value.to_str());
                    return false;
                }
                Expr::List(list) if list.elts.iter().all(Expr::is_string_literal_expr) => {
                    for elt in &list.elts {
                        if let Expr::StringLiteral(s) = elt {
                            self.record_read_on(root, s.value.to_str());
                        }
                    }
                    return false;
                }
                _ => {}
            }
        }
        if self.chain_roots_at_frame_or_derived(&sub.value).is_some() {
            self.with_frame_chain(|this| {
                let preserves = this.scan_frame_chain_expr(checker, &sub.value);
                this.scan_chained_subscript_slice(checker, sub, preserves);
            });
            return false;
        }
        // Peel non-frame subscript chains iteratively so deep `x[0][0]...` stays O(N).
        let mut chain: Vec<&'a ExprSubscript> = vec![sub];
        let mut cursor: &'a Expr = &sub.value;
        while let Expr::Subscript(inner) = cursor {
            chain.push(inner);
            cursor = &inner.value;
        }
        let saw_col = self.scan_unconditional_reads(checker, cursor, in_frame_context);
        for link in chain.into_iter().rev() {
            let _ = self.scan_unconditional_reads(checker, &link.slice, false);
        }
        saw_col
    }

    fn scan_call_read(
        &mut self,
        checker: &Checker<'a>,
        call: &'a ExprCall,
        in_frame_context: bool,
    ) -> bool {
        if in_frame_context
            && is_pandas_function(checker, &call.func, "col")
            && call.arguments.keywords.is_empty()
            && let [Expr::StringLiteral(s)] = call.arguments.args.as_ref()
        {
            self.record_deferred_col_read(s.value.to_str());
            return true;
        }
        if let Expr::Attribute(attr) = call.func.as_ref() {
            // Peel method-call chains iteratively so deep `.copy()` chains stay O(N) / O(1) stack,
            // stopping before `pd.col(...)` so deferred column expressions keep frame context.
            let mut chain: Vec<&'a ExprCall> = vec![call];
            let mut cursor: &'a Expr = &attr.value;
            while let Expr::Call(inner) = cursor
                && !is_pandas_function(checker, &inner.func, "col")
                && let Expr::Attribute(inner_attr) = inner.func.as_ref()
            {
                chain.push(inner);
                cursor = &inner_attr.value;
            }
            if self.chain_roots_at_frame_or_derived(cursor).is_some() {
                self.with_frame_chain(|this| {
                    let _ = this.scan_frame_chain_expr(checker, cursor);
                    for link in chain.into_iter().rev() {
                        this.apply_frame_chain_call_link(checker, link);
                    }
                });
                return false;
            }
            let saw_col = self.scan_unconditional_reads(checker, cursor, in_frame_context);
            let inner_arg_ctx = in_frame_context && saw_col;
            for link in chain.into_iter().rev() {
                for arg in &link.arguments.args {
                    let _ = self.scan_unconditional_reads(checker, arg, inner_arg_ctx);
                }
                for kw in &link.arguments.keywords {
                    let _ = self.scan_unconditional_reads(checker, &kw.value, inner_arg_ctx);
                }
            }
            return saw_col;
        }
        let mut saw_col = self.scan_unconditional_reads(checker, &call.func, in_frame_context);
        // Only builtin `abs(pd.col(...))` evaluates a deferred column via `__abs__`; plain calls
        // like `str(pd.col("cost"))` inspect the expression object without touching frame columns.
        let arg_ctx = in_frame_context
            && matches!(
                call.func.as_ref(),
                Expr::Name(n)
                    if n.id.as_str() == "abs" && is_unshadowed_builtin(checker, n, self.step_scope)
            );
        for arg in &call.arguments.args {
            saw_col |= self.scan_unconditional_reads(checker, arg, arg_ctx);
        }
        for kw in &call.arguments.keywords {
            saw_col |= self.scan_unconditional_reads(checker, &kw.value, arg_ctx);
        }
        saw_col
    }

    fn record_literal_chain_cols(&mut self, expr: &'a Expr) -> bool {
        match expr {
            Expr::StringLiteral(s) => {
                self.record_deferred_col_read(s.value.to_str());
                true
            }
            Expr::List(list) if list.elts.iter().all(Expr::is_string_literal_expr) => {
                for elt in &list.elts {
                    if let Expr::StringLiteral(s) = elt {
                        self.record_deferred_col_read(s.value.to_str());
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn scan_chained_subscript_slice(
        &mut self,
        checker: &Checker<'a>,
        sub: &'a ExprSubscript,
        preserves_cols: bool,
    ) {
        let is_loc = matches!(
            sub.value.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "loc"
        );
        if is_loc
            && let Expr::Tuple(tuple) = sub.slice.as_ref()
            && let [rows, cols] = tuple.elts.as_slice()
        {
            let _ = self.scan_unconditional_reads(checker, rows, true);
            let root = self.temp_chain.root.unwrap_or(self.frame_name);
            let unambiguous_two_axis = rows.is_slice_expr()
                || is_strict_boolean_mask(checker, rows, Some(root), KnownFrames::Single(root));
            if !(preserves_cols && unambiguous_two_axis && self.record_literal_chain_cols(cols)) {
                let _ = self.scan_unconditional_reads(checker, cols, true);
            }
        } else if is_loc || !(preserves_cols && self.record_literal_chain_cols(&sub.slice)) {
            let _ = self.scan_unconditional_reads(checker, &sub.slice, true);
        }
    }

    fn with_frame_chain(&mut self, f: impl FnOnce(&mut Self)) {
        let prev = std::mem::take(&mut self.temp_chain);
        f(self);
        self.temp_chain = prev;
    }

    /// Iteratively scans a chain rooted at `self.frame_name` or a tracked derived frame,
    /// returning whether the chain preserves original frame columns for literal subscript reads.
    fn scan_frame_chain_expr(&mut self, checker: &Checker<'a>, expr: &'a Expr) -> bool {
        let mut links: Vec<&'a Expr> = Vec::new();
        let mut cursor = expr;
        loop {
            if self.frame_or_derived_name(cursor).is_some() {
                break;
            }
            match cursor {
                Expr::Call(call) if matches!(call.func.as_ref(), Expr::Attribute(_)) => {
                    let Expr::Attribute(attr) = call.func.as_ref() else {
                        break;
                    };
                    links.push(cursor);
                    cursor = &attr.value;
                }
                Expr::Subscript(sub) => {
                    links.push(cursor);
                    cursor = match sub.value.as_ref() {
                        Expr::Attribute(attr) if attr.attr.as_str() == "loc" => &attr.value,
                        other => other,
                    };
                }
                Expr::Attribute(attr) if attr.attr.as_str() == "loc" => {
                    cursor = &attr.value;
                }
                _ => break,
            }
        }
        let root = self.frame_or_derived_name(cursor);
        let mut preserves_cols = root.is_some();
        if let Some(root_name) = root {
            self.temp_chain.root = Some(root_name);
        } else {
            let _ = self.scan_unconditional_reads(checker, cursor, false);
        }
        let root_for_filter = root.unwrap_or(self.frame_name);
        for link in links.into_iter().rev() {
            match link {
                Expr::Call(call) => {
                    preserves_cols &= self.apply_frame_chain_call_link(checker, call);
                }
                Expr::Subscript(sub) => {
                    self.scan_chained_subscript_slice(checker, sub, preserves_cols);
                    preserves_cols &=
                        is_row_filter_subscript(checker, sub, KnownFrames::Single(root_for_filter));
                }
                _ => {}
            }
        }
        preserves_cols
    }

    fn apply_frame_chain_call_link(&mut self, checker: &Checker<'a>, call: &'a ExprCall) -> bool {
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return false;
        };
        for arg in &call.arguments.args {
            let _ = self.scan_unconditional_reads(checker, arg, true);
        }
        for kw in &call.arguments.keywords {
            let _ = self.scan_unconditional_reads(checker, &kw.value, true);
            if attr.attr.as_str() == "assign"
                && let Some(arg) = &kw.arg
            {
                self.temp_chain.added.insert(arg.as_str());
            }
        }
        if attr.attr.as_str() == "join" {
            if let Some(other) = extract_unconditional_overlap_join_target(&call.arguments)
                && let Some(local) = extract_constructed_frame_read(
                    checker,
                    other,
                    &self.local_frames,
                    self.step_scope,
                    self.known_frames(None),
                )
            {
                local.data.for_each_col(|col, _| {
                    self.temp_chain.added.insert(col);
                });
            } else {
                self.temp_chain.joined = true;
            }
        } else if attr.attr.as_str() == "merge" {
            self.temp_chain.joined = true;
        }
        match attr.attr.as_str() {
            "assign" | "join" | "copy" | "head" | "tail" | "fillna" => true,
            "dropna" => is_row_only_dropna(&call.arguments),
            "astype" => !has_inplace_or_variadic_kwargs(&call.arguments),
            "query" => {
                !has_inplace_or_variadic_kwargs(&call.arguments)
                    && is_safe_query_arguments(&call.arguments)
            }
            "sort_index" => is_column_preserving_sort(&call.arguments, 0),
            "sort_values" => is_column_preserving_sort(&call.arguments, 1),
            _ => false,
        }
    }

    fn peel_step_frame_expr<'b>(&self, expr: &'b Expr) -> Option<(&'b str, Vec<&'b Expr>)> {
        let mut links: Vec<&'b Expr> = Vec::new();
        let mut cursor = expr;
        loop {
            if let Expr::Name(n) = cursor {
                let id = n.id.as_str();
                if id == self.frame_name || self.derived_frames.contains_key(id) {
                    return Some((id, links));
                }
                return None;
            }
            match cursor {
                Expr::Call(call) => {
                    let Expr::Attribute(attr) = call.func.as_ref() else {
                        return None;
                    };
                    links.push(cursor);
                    cursor = &attr.value;
                }
                Expr::Subscript(sub) => {
                    links.push(cursor);
                    cursor = match sub.value.as_ref() {
                        Expr::Attribute(attr) if attr.attr.as_str() == "loc" => &attr.value,
                        other => other,
                    };
                }
                _ => return None,
            }
        }
    }

    fn apply_links_to_cols(
        checker: &Checker<'a>,
        step_scope: Option<ScopeId>,
        known: KnownFrames<'a, '_>,
        local_frames: &LocalFrameStore<'a>,
        cols: &mut Rc<FrameCols<'a>>,
        links: Vec<&'a Expr>,
    ) {
        for link in links.into_iter().rev() {
            match link {
                Expr::Call(call) => {
                    Self::apply_method_to_cols(
                        checker,
                        step_scope,
                        known,
                        local_frames,
                        cols,
                        call,
                    );
                }
                Expr::Subscript(sub) => {
                    if !is_row_filter_subscript(checker, sub, known) {
                        FrameCols::mark_unknown(cols);
                    }
                }
                _ => FrameCols::mark_unknown(cols),
            }
        }
    }

    fn apply_method_to_cols(
        checker: &Checker<'a>,
        step_scope: Option<ScopeId>,
        known: KnownFrames<'a, '_>,
        local_frames: &LocalFrameStore<'a>,
        cols: &mut Rc<FrameCols<'a>>,
        call: &'a ExprCall,
    ) {
        let Expr::Attribute(attr) = call.func.as_ref() else {
            FrameCols::mark_unknown(cols);
            return;
        };
        let arguments = &call.arguments;
        match attr.attr.as_str() {
            "assign" => {
                if !is_safe_assign_arguments(checker, step_scope, arguments, known) {
                    FrameCols::mark_unknown(cols);
                    return;
                }
                for kw in &arguments.keywords {
                    if let Some(arg) = &kw.arg {
                        FrameCols::add_assign_col(cols, arg.as_str());
                    }
                }
            }
            "join" => {
                let Some(other) = extract_unconditional_overlap_join_target(arguments) else {
                    FrameCols::mark_unknown(cols);
                    return;
                };
                if let Some(local) =
                    extract_constructed_frame_read(checker, other, local_frames, step_scope, known)
                {
                    local.data.for_each_col(|col, site| {
                        FrameCols::add_join_col(cols, col, site);
                    });
                } else {
                    FrameCols::mark_joined_unknown(cols);
                }
            }
            m if is_column_preserving_frame_method(m, arguments) => {}
            _ => {
                FrameCols::mark_unknown(cols);
            }
        }
    }

    fn apply_frame_expr(
        &mut self,
        checker: &Checker<'a>,
        expr: &'a Expr,
        move_hint: Option<MoveHint<'_, 'a>>,
    ) {
        let Some((root, links)) = self.peel_step_frame_expr(expr) else {
            self.mark_unknown_columns();
            return;
        };
        if root != self.frame_name {
            // Never snapshot a live plain alias (`frame = out`) as an independent copy, because
            // mutations through `out` also mutate `frame`.
            if links.is_empty() && !move_hint.is_some_and(|h| h.can_move(root)) {
                self.invalidate_all();
                return;
            }
            let derived = if move_hint.is_some_and(|h| h.can_move(root)) {
                self.derived_frames.remove(root)
            } else if let Some(existing) = self.derived_frames.get_mut(root) {
                FrameCols::compact_if_deep(existing);
                Some(Rc::clone(existing))
            } else {
                None
            };
            let Some(mut target_cols) = derived else {
                self.mark_unknown_columns();
                return;
            };
            let prev_unknown = self.frame_cols.is_unknown_columns();
            let known = self.known_frames(Some(root));
            Self::apply_links_to_cols(
                checker,
                self.step_scope,
                known,
                &self.local_frames,
                &mut target_cols,
                links,
            );
            if prev_unknown {
                FrameCols::mark_unknown(&mut target_cols);
            }
            self.frame_cols = target_cols;
            return;
        }
        if links.is_empty() {
            return;
        }
        let known = KnownFrames::Step {
            frame: self.frame_name,
            extra: None,
            derived: &self.derived_frames,
            locals: &self.local_frames,
        };
        Self::apply_links_to_cols(
            checker,
            self.step_scope,
            known,
            &self.local_frames,
            &mut self.frame_cols,
            links,
        );
    }

    fn extract_derived_frame(
        &mut self,
        checker: &Checker<'a>,
        expr: &'a Expr,
        move_hint: Option<MoveHint<'_, 'a>>,
    ) -> Option<Rc<FrameCols<'a>>> {
        let (root, links) = self.peel_step_frame_expr(expr)?;
        // Never snapshot a live plain alias (`out = frame`) as an independent copy, because
        // mutations through `out` also mutate `frame`.
        if links.is_empty() && !move_hint.is_some_and(|h| h.can_move(root)) {
            return None;
        }
        let mut cols = if root == self.frame_name {
            FrameCols::compact_if_deep(&mut self.frame_cols);
            Rc::clone(&self.frame_cols)
        } else if move_hint.is_some_and(|h| h.can_move(root)) {
            self.derived_frames.remove(root)?
        } else {
            let existing = self.derived_frames.get_mut(root)?;
            FrameCols::compact_if_deep(existing);
            Rc::clone(existing)
        };
        if !links.is_empty() {
            let known = self.known_frames(Some(root));
            Self::apply_links_to_cols(
                checker,
                self.step_scope,
                known,
                &self.local_frames,
                &mut cols,
                links,
            );
        }
        (!cols.is_unknown_columns()).then_some(cols)
    }

    fn handle_assign(
        &mut self,
        checker: &Checker<'a>,
        targets: &'a [Expr],
        value: &'a Expr,
        move_hint: Option<MoveHint<'_, 'a>>,
    ) {
        let _ = self.scan_unconditional_reads(checker, value, false);
        self.check_expr_mutations(checker, value);
        for target in targets {
            self.scan_target_reads(checker, target);
            self.check_target_subexpr_mutations(checker, target);
        }
        match targets {
            [Expr::Name(target)] => {
                let name = target.id.as_str();
                if name == self.frame_name {
                    self.apply_frame_expr(checker, value, move_hint);
                } else {
                    let hint =
                        move_hint.map(|h| MoveHint::new(h.stmt_idx, h.last_uses, Some(name)));
                    if let Expr::Name(src) = value
                        && self.local_frames.alias(name, src.id.as_str())
                    {
                        self.derived_frames.remove(name);
                    } else if let Some(local) =
                        self.extract_constructed_frame_assign(checker, value, hint)
                    {
                        self.derived_frames.remove(name);
                        self.local_frames.insert_new(name, local);
                    } else if let Some(derived) = self.extract_derived_frame(checker, value, hint) {
                        self.local_frames.remove_name(name);
                        self.derived_frames.insert(name, derived);
                    } else {
                        self.local_frames.remove_name(name);
                        self.derived_frames.remove(name);
                    }
                }
            }
            [Expr::Subscript(sub)] => {
                if let Some(col) = frame_write_literal_column(checker, sub, self.frame_name) {
                    self.mutates_frame_inplace = true;
                    FrameCols::add_assign_col(&mut self.frame_cols, col);
                } else if let Some(root) = target_root_name(&sub.value)
                    && let Some(col) = frame_write_literal_column(checker, sub, root)
                    && let Some(derived) = self.derived_frames.get_mut(root)
                {
                    self.mutates_frame_inplace = true;
                    FrameCols::add_assign_col(derived, col);
                } else if let Expr::Name(target) = sub.value.as_ref()
                    && let Some(local) = self.local_frames.get_mut(target.id.as_str())
                {
                    if local.is_series {
                        // Index assignment on a `Series` mutates rows, not its column name.
                    } else if let Expr::StringLiteral(s) = sub.slice.as_ref() {
                        LocalFrameData::upsert(&mut local.data, s.value.to_str(), sub.range());
                    } else {
                        self.local_frames.invalidate_slot(target.id.as_str());
                    }
                } else {
                    self.invalidate_all();
                }
            }
            [Expr::Attribute(_)] => {
                // Attribute write such as `other.columns = [...]` can rename columns via an alias.
                self.invalidate_all();
            }
            _ => {
                if targets.iter().any(|t| !t.is_name_expr())
                    || !matches!(value, Expr::Tuple(_) | Expr::List(_))
                {
                    self.invalidate_all();
                } else {
                    for target in targets {
                        collect_target_names(target, &mut |name| {
                            self.invalidate_name(name);
                        });
                    }
                }
            }
        }
    }
    fn handle_func_def(&mut self, checker: &Checker<'a>, inner: &'a StmtFunctionDef) {
        if !inner.decorator_list.is_empty() {
            self.invalidate_all();
            return;
        }
        self.invalidate_name(inner.name.as_str());
        for name in collect_nonlocal_names(inner) {
            self.invalidate_name(name);
        }
        for param in &inner.parameters {
            if let Some(default) = param.default() {
                self.check_expr_mutations(checker, default);
            }
            if let Some(ann) = param.annotation() {
                self.check_expr_mutations(checker, ann);
            }
        }
        if let Some(ret) = inner.returns.as_deref() {
            self.check_expr_mutations(checker, ret);
        }
    }

    fn handle_delete(&mut self, checker: &Checker<'a>, targets: &'a [Expr]) {
        for target in targets {
            self.check_target_subexpr_mutations(checker, target);
            if !target.is_name_expr() {
                self.invalidate_all();
            } else if let Some(root) = target_root_name(target) {
                self.invalidate_name(root);
            }
        }
    }

    fn handle_aug_assign(
        &mut self,
        checker: &Checker<'a>,
        aug: &'a ruff_python_ast::StmtAugAssign,
    ) {
        self.scan_target_reads(checker, &aug.target);
        self.check_target_subexpr_mutations(checker, &aug.target);
        let _ = self.scan_unconditional_reads(checker, &aug.value, false);
        self.check_expr_mutations(checker, &aug.value);
        if !aug.target.is_name_expr() {
            self.invalidate_all();
        } else if let Some(root) = target_root_name(&aug.target) {
            self.invalidate_name(root);
        }
    }

    fn handle_compound_stmt(&mut self, checker: &Checker<'a>, stmt: &'a Stmt) -> bool {
        let frame_name = self.frame_name;
        let effects = collect_stmt_effects(checker, self.step_scope, stmt, &|name| {
            name == frame_name || self.derived_frames.contains_key(name)
        });
        if effects.has_alias_mutation || effects.mutated_names.contains(self.frame_name) {
            self.mark_unknown_columns();
        }
        if effects.has_alias_mutation {
            self.local_frames.clear();
            self.derived_frames.clear();
        } else {
            for name in effects.mutated_names {
                self.local_frames.remove_name(name);
                self.derived_frames.remove(name);
            }
        }
        if stmt_has_early_exit(stmt) {
            self.mark_unknown_columns();
            return true;
        }
        false
    }

    fn extract_constructed_frame_assign(
        &mut self,
        checker: &Checker<'a>,
        expr: &'a Expr,
        move_hint: Option<MoveHint<'_, 'a>>,
    ) -> Option<LocalFrame<'a>> {
        let (cursor, links) = peel_constructed_frame_links(checker, expr)?;
        let (mut local, moved_df_name) = match cursor {
            Expr::Name(name) => {
                let id = name.id.as_str();
                let local = self
                    .local_frames
                    .take_or_clone(id, move_hint.is_some_and(|h| h.can_move(id)))?;
                let extra = (!local.is_series).then_some(id);
                (local, extra)
            }
            _ => (construct_base_local_frame(checker, cursor)?, None),
        };
        let known = self.known_frames(moved_df_name);
        apply_constructed_frame_links(checker, self.step_scope, known, &mut local, links)?;
        Some(local)
    }
}

fn is_safe_local_inplace_arg<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    known: KnownFrames<'_, '_>,
    expr: &'a Expr,
) -> bool {
    let ctx = NonGenCtx::new();
    is_scalar_literal_expr(expr)
        || is_inline_flat_non_dict_iterable(checker, scope, expr, &ctx)
        || is_non_generator_data_arg(checker, scope, expr, known, &ctx)
        || matches!(
            expr,
            Expr::Dict(d)
                if d.items.iter().all(|it| {
                    it.key.is_some()
                        && (is_scalar_literal_expr(&it.value)
                            || is_non_generator_data_arg(checker, scope, &it.value, known, &ctx))
                })
        )
}

fn is_local_only_inplace_call<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    known: KnownFrames<'_, '_>,
    call: &'a ExprCall,
    attr: &'a ruff_python_ast::ExprAttribute,
) -> bool {
    let method = attr.attr.as_str();
    lists_every_argument(&call.arguments)
        && !helper_object_call_suspicious(checker, attr, &call.arguments)
        && call
            .arguments
            .find_keyword("inplace")
            .is_some_and(|kw| matches!(&kw.value, Expr::BooleanLiteral(b) if b.value))
        && matches!(
            method,
            "fillna"
                | "dropna"
                | "ffill"
                | "bfill"
                | "replace"
                | "drop"
                | "rename"
                | "reset_index"
                | "set_index"
                | "sort_values"
                | "sort_index"
                | "clip"
                | "interpolate"
                | "astype"
        )
        && call
            .arguments
            .args
            .iter()
            .all(|arg| is_safe_local_inplace_arg(checker, scope, known, arg))
        && call.arguments.keywords.iter().all(|kw| {
            kw.arg.as_deref() == Some("inplace")
                || is_safe_local_inplace_arg(checker, scope, known, &kw.value)
        })
        && match method {
            "sort_values" | "sort_index" => call
                .arguments
                .find_keyword("key")
                .is_none_or(|kw| kw.value.is_none_literal_expr()),
            "rename" => {
                call.arguments.args.is_empty()
                    && call.arguments.find_keyword("mapper").is_none()
                    && call.arguments.keywords.iter().all(|kw| {
                        !matches!(kw.arg.as_deref(), Some("index" | "columns"))
                            || matches!(kw.value, Expr::Dict(_) | Expr::NoneLiteral(_))
                    })
            }
            _ => true,
        }
}

struct StepMutationScan<'a, 'b> {
    builder: &'b mut StepSummaryBuilder<'a>,
    checker: &'b Checker<'a>,
    depth: u16,
}

impl<'a> StepMutationScan<'a, '_> {
    fn is_fully_invalidated(&self) -> bool {
        self.builder.frame_cols.is_unknown_columns()
            && self.builder.local_frames.is_empty()
            && self.builder.derived_frames.is_empty()
    }

    fn visit_attr_call_chain(
        &mut self,
        outer_call: &'a ExprCall,
        outer_attr: &'a ruff_python_ast::ExprAttribute,
    ) {
        let (base, chain) = peel_attr_call_chain(self.checker, outer_call, outer_attr);
        self.visit_expr(base);
        if self.is_fully_invalidated() {
            return;
        }
        let mut base_info = {
            let known = self.builder.known_frames(None);
            ChainBaseInfo::for_step(
                self.checker,
                base,
                &|name| self.builder.is_tracked_step_name(name),
                known,
            )
        };
        for (idx, (link_call, link_attr)) in chain.into_iter().rev().enumerate() {
            if is_inplace_method_call(link_call, link_attr) {
                let local_only = idx == 0
                    && base.is_name_expr()
                    && base_info.root.is_some_and(|r| {
                        r != self.builder.frame_name && self.builder.local_frames.contains_key(r)
                    })
                    && is_local_only_inplace_call(
                        self.checker,
                        self.builder.step_scope,
                        self.builder.known_frames(None),
                        link_call,
                        link_attr,
                    );
                if !local_only {
                    self.builder.invalidate_all();
                    return;
                }
                self.builder.local_frames.clear();
                self.builder.derived_frames.clear();
                for arg in &link_call.arguments.args {
                    self.visit_expr(arg);
                    if self.is_fully_invalidated() {
                        return;
                    }
                }
                for kw in &link_call.arguments.keywords {
                    self.visit_expr(&kw.value);
                    if self.is_fully_invalidated() {
                        return;
                    }
                }
                // Any subsequent call operates on the result of an in-place method (`None`/mutated).
                base_info.kind = ChainBaseKind::Unsafe;
                continue;
            }
            let link_ok = {
                let is_tracked = |name: &str| self.builder.is_tracked_step_name(name);
                let known = self.builder.known_frames(None);
                let link_ctx = StepLinkCtx {
                    checker: self.checker,
                    scope: self.builder.step_scope,
                    frame_name: Some(self.builder.frame_name),
                    is_tracked: &is_tracked,
                    known,
                };
                is_safe_step_chain_link(&link_ctx, link_call, link_attr, &mut base_info)
            };
            if !link_ok {
                self.builder.invalidate_all();
                return;
            }
            for arg in &link_call.arguments.args {
                self.visit_expr(arg);
                if self.is_fully_invalidated() {
                    return;
                }
            }
            for kw in &link_call.arguments.keywords {
                self.visit_expr(&kw.value);
                if self.is_fully_invalidated() {
                    return;
                }
            }
        }
    }
}

impl<'a> Visitor<'a> for StepMutationScan<'a, '_> {
    fn visit_expr(&mut self, inner: &'a Expr) {
        if self.is_fully_invalidated() {
            return;
        }
        if self.depth >= MAX_STEP_SCAN_DEPTH {
            self.builder.invalidate_all();
            return;
        }
        if let Expr::BinOp(binop) = inner {
            let mut stack: Vec<&'a Expr> = vec![&binop.right, &binop.left];
            while let Some(cur) = stack.pop() {
                if self.is_fully_invalidated() {
                    return;
                }
                if let Expr::BinOp(nested) = cur {
                    stack.push(&nested.right);
                    stack.push(&nested.left);
                } else {
                    self.visit_expr(cur);
                }
            }
            return;
        }
        self.depth += 1;
        self.visit_expr_inner(inner);
        self.depth -= 1;
    }
}

impl<'a> StepMutationScan<'a, '_> {
    fn visit_expr_inner(&mut self, inner: &'a Expr) {
        if expr_has_implicit_iter_or_control_effect(self.checker, self.builder.step_scope, inner) {
            self.builder.invalidate_all();
            return;
        }
        if let Expr::Named(named) = inner {
            collect_target_names(&named.target, &mut |name| {
                self.builder.invalidate_name(name);
            });
        }
        if let Expr::Call(call) = inner
            && let Expr::Attribute(attr) = call.func.as_ref()
            && matches!(
                attr.value.as_ref(),
                Expr::Call(inner_call)
                    if matches!(
                        inner_call.func.as_ref(),
                        Expr::Attribute(inner_attr)
                            if !is_module_name(self.checker, &inner_attr.value)
                    )
            )
        {
            self.visit_attr_call_chain(call, attr);
            return;
        }
        if let Some(mutated) = inplace_mutated_name(inner) {
            let local_only = matches!(
                inner,
                Expr::Call(c)
                    if matches!(
                        c.func.as_ref(),
                        Expr::Attribute(a)
                            if matches!(a.value.as_ref(), Expr::Name(n) if self.builder.local_frames.contains_key(n.id.as_str()))
                                && is_local_only_inplace_call(
                                    self.checker,
                                    self.builder.step_scope,
                                    self.builder.known_frames(None),
                                    c,
                                    a,
                                )
                    )
            );
            if mutated == self.builder.frame_name || !local_only {
                self.builder.mark_unknown_columns();
            }
            self.builder.local_frames.clear();
            self.builder.derived_frames.clear();
        } else if let Expr::Call(call) = inner
            && !is_safe_step_helper_call(
                self.checker,
                self.builder.step_scope,
                call,
                self.builder.known_frames(None),
                &|name| self.builder.is_tracked_step_name(name),
            )
        {
            self.builder.invalidate_all();
            return;
        }
        visitor::walk_expr(self, inner);
    }
}

fn summarize_step_function<'a>(
    checker: &Checker<'a>,
    func: &'a StmtFunctionDef,
    frame_name: &'a str,
    step_scope: Option<ScopeId>,
) -> StepSummary<'a> {
    let mut builder = StepSummaryBuilder::new(frame_name, step_scope);
    if body_has_yield(&func.body) || body_has_mutating_generator(checker, step_scope, &func.body) {
        return StepSummary {
            func,
            reads: Vec::new(),
            added_assign: Vec::new(),
            added_join: Vec::new(),
            added_set: Rc::default(),
            pure_reads_set: Rc::default(),
            unknown_columns: true,
            mutates_frame_inplace: false,
        };
    }

    let last_uses = collect_suite_last_uses(&func.body);
    let mut expire_at: Vec<Vec<&'a str>> = vec![Vec::new(); func.body.len()];
    for (&name, &(last_idx, _)) in &last_uses {
        if let Some(bucket) = expire_at.get_mut(last_idx) {
            bucket.push(name);
        }
    }
    let mut returned_value = false;
    for (idx, stmt) in func.body.iter().enumerate() {
        if idx == 0 && is_docstring_stmt(stmt) {
            continue;
        }
        let hint = MoveHint::new(idx, &last_uses, None);
        match stmt {
            Stmt::Pass(_) => {}
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                for_each_import_bound_name(stmt, &mut |bound| {
                    builder.invalidate_name(bound);
                });
            }
            Stmt::If(_)
            | Stmt::For(_)
            | Stmt::While(_)
            | Stmt::Try(_)
            | Stmt::Match(_)
            | Stmt::With(_) => {
                if builder.handle_compound_stmt(checker, stmt) {
                    break;
                }
            }
            Stmt::FunctionDef(inner) => builder.handle_func_def(checker, inner),
            Stmt::Delete(del) => builder.handle_delete(checker, &del.targets),
            Stmt::Assign(assign) => {
                builder.handle_assign(checker, &assign.targets, &assign.value, Some(hint));
            }
            Stmt::AnnAssign(ann) => {
                builder.check_expr_mutations(checker, &ann.annotation);
                if let Some(value) = ann.value.as_deref() {
                    builder.handle_assign(
                        checker,
                        std::slice::from_ref(ann.target.as_ref()),
                        value,
                        Some(hint),
                    );
                } else {
                    builder.check_target_subexpr_mutations(checker, &ann.target);
                }
            }
            Stmt::AugAssign(aug) => builder.handle_aug_assign(checker, aug),
            Stmt::Assert(assert_stmt) => {
                builder.check_expr_mutations(checker, &assert_stmt.test);
                if let Some(msg) = assert_stmt.msg.as_deref() {
                    builder.check_expr_mutations(checker, msg);
                }
            }
            Stmt::Expr(expr_stmt) => {
                let _ = builder.scan_unconditional_reads(checker, &expr_stmt.value, false);
                builder.check_expr_mutations(checker, &expr_stmt.value);
            }
            Stmt::Return(ret) => {
                if let Some(value) = ret.value.as_deref() {
                    returned_value = true;
                    let _ = builder.scan_unconditional_reads(checker, value, false);
                    builder.check_expr_mutations(checker, value);
                    builder.apply_frame_expr(checker, value, Some(hint));
                }
                break;
            }
            Stmt::Raise(_) => {
                builder.mark_unknown_columns();
                break;
            }
            _ => {
                builder.invalidate_all();
            }
        }
        for name in &expire_at[idx] {
            builder.local_frames.remove_name(name);
            builder.derived_frames.remove(name);
        }
    }

    if !returned_value {
        builder.mark_unknown_columns();
    }

    let frame_cols = if builder.frame_cols.parent.is_some() {
        builder.frame_cols.flatten()
    } else {
        Rc::unwrap_or_clone(builder.frame_cols)
    };
    StepSummary::from_frame_cols(
        func,
        builder.reads,
        frame_cols,
        builder.mutates_frame_inplace,
    )
}

fn is_safe_step_helper_call<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    call: &'a ExprCall,
    known: KnownFrames<'a, '_>,
    is_tracked: &dyn Fn(&str) -> bool,
) -> bool {
    match call.func.as_ref() {
        Expr::Attribute(attr) => {
            let is_deferred_col =
                is_deferred_col_method(attr.attr.as_str()) && is_pd_col_chain(checker, &attr.value);
            if is_non_pandas_numpy_module(checker, &attr.value)
                || has_inplace_or_variadic_kwargs(&call.arguments)
                || (!is_deferred_col
                    && helper_object_call_suspicious(checker, attr, &call.arguments))
                || call_consumes_unproven_iterable_known(checker, scope, call, known)
                || (!is_deferred_col
                    && helper_method_takes_tracked_arg(
                        checker,
                        attr,
                        &call.arguments,
                        known,
                        is_tracked,
                    ))
            {
                return false;
            }
            if is_deferred_col {
                return true;
            }
            match attr.attr.as_str() {
                "assign" => {
                    if pandas_chain_root(checker, &attr.value, known).is_some_and(is_tracked)
                        || chain_roots_at_pandas_constructor(checker, &attr.value)
                    {
                        is_safe_assign_arguments(checker, scope, &call.arguments, known)
                    } else {
                        is_safe_untracked_assign_arguments(
                            checker,
                            scope,
                            &attr.value,
                            &call.arguments,
                            known,
                        )
                    }
                }
                "isin" => is_safe_pandas_method_receiver(checker, &attr.value, is_tracked, known),
                "join" if attr.value.is_string_literal_expr() => true,
                "join" => {
                    pandas_chain_root(checker, &attr.value, known)
                        .is_some_and(|r| known.contains(r) || is_tracked(r))
                        && call.arguments.find_argument_value("other", 0).is_some()
                }
                "DataFrame" | "Series" | "col" => {
                    is_module_name(checker, &attr.value)
                        && checker.resolves_unambiguously_to_module(&attr.value, "pandas")
                }
                "sort_values" | "sort_index" => {
                    call.arguments
                        .find_keyword("key")
                        .is_none_or(|kw| kw.value.is_none_literal_expr())
                        && is_safe_pandas_method_receiver(checker, &attr.value, is_tracked, known)
                }
                "query" => {
                    is_safe_query_arguments(&call.arguments)
                        && is_safe_pandas_method_receiver(checker, &attr.value, is_tracked, known)
                }
                "copy" | "head" | "tail" | "fillna" | "dropna" | "astype" | "sum" | "mean"
                | "std" | "var" | "min" | "max" | "median" | "abs" | "round" | "clip" | "isna"
                | "notna" => {
                    is_safe_pandas_method_receiver(checker, &attr.value, is_tracked, known)
                }
                _ => false,
            }
        }
        Expr::Name(n) => {
            if is_direct_pandas_constructor_or_col(checker, &call.func) {
                return !has_inplace_or_variadic_kwargs(&call.arguments)
                    && !call_consumes_unproven_iterable_known(checker, scope, call, known);
            }
            is_safe_builtin_call(checker, scope, n, &call.arguments)
        }
        _ => false,
    }
}

fn has_inplace_or_variadic_kwargs(arguments: &Arguments) -> bool {
    arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.keywords.iter().any(|kw| {
            kw.arg.is_none()
                || (kw.arg.as_deref() == Some("inplace")
                    && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
        })
}

fn is_column_preserving_sort(arguments: &Arguments, axis_pos: usize) -> bool {
    if !lists_every_argument(arguments) || has_inplace_or_variadic_kwargs(arguments) {
        return false;
    }
    if arguments
        .find_keyword("key")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
    {
        return false;
    }
    let ignores_index = arguments
        .find_keyword("ignore_index")
        .is_some_and(|kw| !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value));
    if !ignores_index {
        return true;
    }
    match arguments.find_argument_value("axis", axis_pos) {
        None => true,
        Some(Expr::NumberLiteral(num)) => matches!(&num.value, Number::Int(i) if *i == Int::ZERO),
        Some(Expr::StringLiteral(s)) => matches!(s.value.to_str(), "index" | "rows"),
        _ => false,
    }
}

fn is_row_only_dropna(arguments: &Arguments) -> bool {
    if !lists_every_argument(arguments) || has_inplace_or_variadic_kwargs(arguments) {
        return false;
    }
    match arguments.find_argument_value("axis", 0) {
        None => true,
        Some(Expr::NumberLiteral(num)) => matches!(&num.value, Number::Int(i) if *i == Int::ZERO),
        Some(Expr::StringLiteral(s)) => matches!(s.value.to_str(), "index" | "rows"),
        _ => false,
    }
}

fn extract_unconditional_overlap_join_target(arguments: &Arguments) -> Option<&Expr> {
    if !lists_every_argument(arguments) || arguments.args.len() > 1 {
        return None;
    }
    if arguments.args.len() == 1 && arguments.find_keyword("other").is_some() {
        return None;
    }
    if arguments.keywords.iter().any(|kw| {
        kw.arg
            .as_deref()
            .is_some_and(|arg| matches!(arg, "suffixes" | "lsuffix" | "rsuffix"))
    }) {
        return None;
    }
    arguments.find_argument_value("other", 0)
}

fn peel_constructed_frame_links<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
) -> Option<(&'a Expr, Vec<(&'a str, &'a Arguments)>)> {
    let mut links: Vec<(&'a str, &'a Arguments)> = Vec::new();
    let mut cursor = expr;
    while let Expr::Call(call) = cursor {
        if is_pandas_function(checker, &call.func, "DataFrame")
            || is_pandas_function(checker, &call.func, "Series")
        {
            break;
        }
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return None;
        };
        if !matches!(attr.attr.as_str(), "assign" | "copy") {
            return None;
        }
        links.push((attr.attr.as_str(), &call.arguments));
        cursor = &attr.value;
    }
    Some((cursor, links))
}

fn construct_base_local_frame<'a>(
    checker: &Checker<'a>,
    cursor: &'a Expr,
) -> Option<LocalFrame<'a>> {
    match cursor {
        Expr::Call(call) if is_pandas_function(checker, &call.func, "DataFrame") => {
            Some(LocalFrame {
                data: Rc::new(LocalFrameData::from_cols(
                    extract_dataframe_constructor_columns(&call.arguments)?,
                )),
                is_series: false,
            })
        }
        Expr::Call(call) if is_pandas_function(checker, &call.func, "Series") => {
            if !lists_every_argument(&call.arguments) {
                return None;
            }
            let kw = call.arguments.find_keyword("name")?;
            let Expr::StringLiteral(s) = &kw.value else {
                return None;
            };
            Some(LocalFrame {
                data: Rc::new(LocalFrameData::from_cols(vec![(
                    s.value.to_str(),
                    kw.range(),
                )])),
                is_series: true,
            })
        }
        _ => None,
    }
}

fn apply_constructed_frame_links<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    known: KnownFrames<'a, '_>,
    local: &mut LocalFrame<'a>,
    links: Vec<(&'a str, &'a Arguments)>,
) -> Option<()> {
    for (method, arguments) in links.into_iter().rev() {
        if method == "assign" {
            if local.is_series || !is_safe_assign_arguments(checker, scope, arguments, known) {
                return None;
            }
            for kw in &arguments.keywords {
                if let Some(arg) = &kw.arg {
                    LocalFrameData::upsert(&mut local.data, arg.as_str(), kw.range());
                }
            }
        }
    }
    Some(())
}

fn extract_constructed_frame_read<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    local_frames: &LocalFrameStore<'a>,
    scope: Option<ScopeId>,
    known: KnownFrames<'a, '_>,
) -> Option<LocalFrame<'a>> {
    let (cursor, links) = peel_constructed_frame_links(checker, expr)?;
    let mut local = match cursor {
        Expr::Name(name) => local_frames.get(name.id.as_str())?.clone(),
        _ => construct_base_local_frame(checker, cursor)?,
    };
    apply_constructed_frame_links(checker, scope, known, &mut local, links)?;
    Some(local)
}

fn extract_dataframe_constructor_columns(arguments: &Arguments) -> Option<Vec<(&str, TextRange)>> {
    if !lists_every_argument(arguments) {
        return None;
    }
    if let Some(columns_arg) = arguments.find_argument_value("columns", 2) {
        let elts = match columns_arg {
            Expr::List(l) => l.elts.as_slice(),
            Expr::Tuple(t) => t.elts.as_slice(),
            _ => return None,
        };
        let mut cols: Vec<(&str, TextRange)> = Vec::with_capacity(elts.len());
        let mut seen: FxHashMap<&str, usize> = FxHashMap::default();
        for elt in elts {
            let Expr::StringLiteral(s) = elt else {
                return None;
            };
            let name = s.value.to_str();
            if let Some(&i) = seen.get(name) {
                cols[i].1 = s.range();
            } else {
                seen.insert(name, cols.len());
                cols.push((name, s.range()));
            }
        }
        return Some(cols);
    }
    let mut cols: Vec<(&str, TextRange)> = Vec::new();
    let mut seen: FxHashMap<&str, usize> = FxHashMap::default();
    if let Some(data_arg) = arguments.find_argument_value("data", 0) {
        let Expr::Dict(dict) = data_arg else {
            return None;
        };
        for item in &dict.items {
            let Some(Expr::StringLiteral(s)) = item.key.as_ref() else {
                return None;
            };
            let name = s.value.to_str();
            if let Some(&i) = seen.get(name) {
                cols[i].1 = s.range();
            } else {
                seen.insert(name, cols.len());
                cols.push((name, s.range()));
            }
        }
    }
    Some(cols)
}

fn frame_write_literal_column<'a>(
    checker: &Checker<'_>,
    sub: &'a ExprSubscript,
    frame_name: &str,
) -> Option<&'a str> {
    if is_name(&sub.value, frame_name) {
        return sub.slice.as_string_literal_expr().map(|s| s.value.to_str());
    }
    if let Expr::Attribute(attr) = sub.value.as_ref()
        && attr.attr.as_str() == "loc"
        && is_name(&attr.value, frame_name)
        && let Expr::Tuple(tuple) = sub.slice.as_ref()
        && let [rows, Expr::StringLiteral(s)] = tuple.elts.as_slice()
        && (rows.is_slice_expr()
            || is_strict_boolean_mask(
                checker,
                rows,
                Some(frame_name),
                KnownFrames::Single(frame_name),
            ))
    {
        return Some(s.value.to_str());
    }
    None
}

pub(crate) fn target_root_name(expr: &Expr) -> Option<&str> {
    let mut cursor = expr;
    loop {
        match cursor {
            Expr::Name(name) => return Some(name.id.as_str()),
            Expr::Subscript(sub) => cursor = &sub.value,
            Expr::Attribute(attr) => cursor = &attr.value,
            _ => return None,
        }
    }
}

pub(crate) fn collect_target_names<'a>(expr: &'a Expr, out: &mut impl FnMut(&'a str)) {
    match expr {
        Expr::Name(name) => out(name.id.as_str()),
        Expr::Tuple(t) => {
            for elt in &t.elts {
                collect_target_names(elt, out);
            }
        }
        Expr::List(l) => {
            for elt in &l.elts {
                collect_target_names(elt, out);
            }
        }
        Expr::Starred(s) => collect_target_names(&s.value, out),
        Expr::Subscript(s) => {
            if let Some(root) = target_root_name(&s.value) {
                out(root);
            }
        }
        Expr::Attribute(a) => {
            if let Some(root) = target_root_name(&a.value) {
                out(root);
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_pattern_names<'a>(pattern: &'a Pattern, out: &mut impl FnMut(&'a str)) {
    struct PatternNameFinder<'b, F> {
        out: &'b mut F,
    }
    impl<'a, F: FnMut(&'a str)> Visitor<'a> for PatternNameFinder<'_, F> {
        fn visit_pattern(&mut self, pattern: &'a Pattern) {
            match pattern {
                Pattern::MatchAs(m) => {
                    if let Some(name) = &m.name {
                        (self.out)(name.as_str());
                    }
                }
                Pattern::MatchStar(m) => {
                    if let Some(name) = &m.name {
                        (self.out)(name.as_str());
                    }
                }
                Pattern::MatchMapping(m) => {
                    if let Some(rest) = m.rest() {
                        (self.out)(rest.as_str());
                    }
                }
                _ => {}
            }
            visitor::walk_pattern(self, pattern);
        }
    }
    let mut finder = PatternNameFinder { out };
    finder.visit_pattern(pattern);
}

fn collect_nonlocal_names(func: &StmtFunctionDef) -> Vec<&str> {
    struct NonlocalFinder<'a> {
        names: Vec<&'a str>,
    }
    impl<'a> StatementVisitor<'a> for NonlocalFinder<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if let Stmt::Nonlocal(nl) = stmt {
                for id in &nl.names {
                    self.names.push(id.as_str());
                }
            }
            walk_stmt(self, stmt);
        }
    }
    let mut finder = NonlocalFinder { names: Vec::new() };
    finder.visit_body(&func.body);
    finder.names
}

fn inplace_mutated_name(expr: &Expr) -> Option<&str> {
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    let mutates = matches!(attr.attr.as_str(), "pop" | "insert" | "update")
        || has_inplace_or_variadic_kwargs(&call.arguments);
    mutates.then(|| target_root_name(&attr.value)).flatten()
}

fn body_has_yield(body: &[Stmt]) -> bool {
    struct YieldFinder {
        found: bool,
    }
    impl<'a> Visitor<'a> for YieldFinder {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                return;
            }
            visitor::walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || matches!(expr, Expr::Lambda(_)) {
                return;
            }
            if matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_)) {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = YieldFinder { found: false };
    finder.visit_body(body);
    finder.found
}

fn stmt_has_early_exit(stmt: &Stmt) -> bool {
    struct ExitFinder {
        found: bool,
    }
    impl<'a> StatementVisitor<'a> for ExitFinder {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found {
                return;
            }
            match stmt {
                Stmt::Return(_) | Stmt::Raise(_) => self.found = true,
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut finder = ExitFinder { found: false };
    finder.visit_stmt(stmt);
    finder.found
}

struct StmtEffects<'a> {
    mutated_names: FxHashSet<&'a str>,
    has_alias_mutation: bool,
}

struct EffectVisitor<'a, 'b> {
    checker: &'b Checker<'a>,
    scope: Option<ScopeId>,
    is_tracked: &'b dyn Fn(&str) -> bool,
    mutated_names: FxHashSet<&'a str>,
    has_alias_mutation: bool,
    depth: u16,
}

impl<'a> Visitor<'a> for EffectVisitor<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(inner) => {
                self.mutated_names.insert(inner.name.as_str());
                for name in collect_nonlocal_names(inner) {
                    self.mutated_names.insert(name);
                }
                if !inner.decorator_list.is_empty()
                    || inner.returns.is_some()
                    || inner
                        .parameters
                        .iter()
                        .any(|p| p.default().is_some() || p.annotation().is_some())
                {
                    self.has_alias_mutation = true;
                }
                return;
            }
            Stmt::ClassDef(inner) => {
                self.mutated_names.insert(inner.name.as_str());
                self.has_alias_mutation = true;
                return;
            }
            Stmt::Assign(a) => {
                for target in &a.targets {
                    if !target.is_name_expr() {
                        self.has_alias_mutation = true;
                    }
                    collect_target_names(target, &mut |n| {
                        self.mutated_names.insert(n);
                    });
                }
            }
            Stmt::AnnAssign(a) => {
                if !a.target.is_name_expr() {
                    self.has_alias_mutation = true;
                }
                collect_target_names(&a.target, &mut |n| {
                    self.mutated_names.insert(n);
                });
            }
            Stmt::AugAssign(a) => {
                self.has_alias_mutation = true;
                if let Some(root) = target_root_name(&a.target) {
                    self.mutated_names.insert(root);
                }
            }
            Stmt::For(f) => {
                if f.is_async
                    || !is_name_only_comp_target(&f.target)
                    || !is_safe_unpack_iter(self.checker, self.scope, &f.target, &f.iter)
                {
                    self.has_alias_mutation = true;
                }
                collect_target_names(&f.target, &mut |n| {
                    self.mutated_names.insert(n);
                });
            }
            Stmt::With(w) => {
                self.has_alias_mutation = true;
                for item in &w.items {
                    if let Some(var) = &item.optional_vars {
                        collect_target_names(var, &mut |n| {
                            self.mutated_names.insert(n);
                        });
                    }
                }
            }
            Stmt::Try(t) => {
                for handler in &t.handlers {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    if let Some(name) = &h.name {
                        self.mutated_names.insert(name.as_str());
                    }
                }
            }
            Stmt::Match(m) => {
                for case in &m.cases {
                    collect_pattern_names(&case.pattern, &mut |n| {
                        self.mutated_names.insert(n);
                    });
                }
            }
            Stmt::Import(i) => {
                for alias in &i.names {
                    let bound = alias
                        .asname
                        .as_deref()
                        .unwrap_or_else(|| alias.name.as_str().split('.').next().unwrap_or(""));
                    self.mutated_names.insert(bound);
                }
            }
            Stmt::ImportFrom(i) => {
                for alias in &i.names {
                    let bound = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                    self.mutated_names.insert(bound);
                }
            }
            Stmt::Delete(d) => {
                for target in &d.targets {
                    if !target.is_name_expr() {
                        self.has_alias_mutation = true;
                    }
                    if let Some(root) = target_root_name(target) {
                        self.mutated_names.insert(root);
                    }
                }
            }
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.depth >= MAX_STEP_SCAN_DEPTH {
            self.has_alias_mutation = true;
            return;
        }
        if let Expr::BinOp(binop) = expr {
            let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
            while let Some(cur) = stack.pop() {
                if let Expr::BinOp(inner) = cur {
                    stack.push(&inner.right);
                    stack.push(&inner.left);
                } else {
                    self.visit_expr(cur);
                }
            }
            return;
        }
        if expr_has_implicit_iter_or_control_effect(self.checker, self.scope, expr) {
            self.has_alias_mutation = true;
        }
        if let Expr::Named(named) = expr {
            collect_target_names(&named.target, &mut |n| {
                self.mutated_names.insert(n);
            });
        }
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attr) = call.func.as_ref()
            && matches!(
                attr.value.as_ref(),
                Expr::Call(inner_call)
                    if matches!(
                        inner_call.func.as_ref(),
                        Expr::Attribute(inner_attr)
                            if !is_module_name(self.checker, &inner_attr.value)
                    )
            )
        {
            self.depth += 1;
            let (base, chain) = peel_attr_call_chain(self.checker, call, attr);
            self.visit_expr(base);
            let mut base_info =
                ChainBaseInfo::for_step(self.checker, base, self.is_tracked, KnownFrames::None);
            for (link_call, link_attr) in chain.into_iter().rev() {
                if is_inplace_method_call(link_call, link_attr) {
                    self.has_alias_mutation = true;
                    if let Some(root) = base_info.root {
                        self.mutated_names.insert(root);
                    }
                    base_info.kind = ChainBaseKind::Unsafe;
                } else {
                    let link_ctx = StepLinkCtx {
                        checker: self.checker,
                        scope: self.scope,
                        frame_name: None,
                        is_tracked: self.is_tracked,
                        known: KnownFrames::None,
                    };
                    if !is_safe_step_chain_link(&link_ctx, link_call, link_attr, &mut base_info) {
                        self.has_alias_mutation = true;
                    }
                }
                for arg in &link_call.arguments.args {
                    self.visit_expr(arg);
                }
                for kw in &link_call.arguments.keywords {
                    self.visit_expr(&kw.value);
                }
            }
            self.depth -= 1;
            return;
        }
        if let Some(name) = inplace_mutated_name(expr) {
            self.has_alias_mutation = true;
            self.mutated_names.insert(name);
        }
        if let Expr::Call(call) = expr
            && !is_safe_step_helper_call(
                self.checker,
                self.scope,
                call,
                KnownFrames::None,
                self.is_tracked,
            )
        {
            self.has_alias_mutation = true;
        }
        self.depth += 1;
        visitor::walk_expr(self, expr);
        self.depth -= 1;
    }
}

fn collect_stmt_effects<'a>(
    checker: &Checker<'a>,
    scope: Option<ScopeId>,
    stmt: &'a Stmt,
    is_tracked: &dyn Fn(&str) -> bool,
) -> StmtEffects<'a> {
    let mut visitor = EffectVisitor {
        checker,
        scope,
        is_tracked,
        mutated_names: FxHashSet::default(),
        has_alias_mutation: false,
        depth: 0,
    };
    visitor.visit_stmt(stmt);
    StmtEffects {
        mutated_names: visitor.mutated_names,
        has_alias_mutation: visitor.has_alias_mutation,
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
