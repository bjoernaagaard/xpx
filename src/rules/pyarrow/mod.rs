pub mod concat_in_loop;
pub mod parquet_null_comparison_filter;
pub mod read_parquet_all_columns;

use ruff_python_ast::{Expr, ExprCall, Stmt};

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::ambiguous_class_binding;

pub const RULES: &[&RuleMeta] = &[
    &parquet_null_comparison_filter::RULE,
    &concat_in_loop::RULE,
    &read_parquet_all_columns::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub(super) fn resolves_to_pyarrow(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    let Some((head, scope)) = expr_head_name(expr).zip(checker.eager_head_binding_scope(expr))
    else {
        return false;
    };
    !has_class_scope_name_collision(sem, &head.id)
        && !ambiguous_class_binding(checker, expr)
        && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        && checker.resolves_unambiguously_to_module(expr, "pyarrow")
}

pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    if let Stmt::For(stmt_for) = stmt
        && checker.is_rule_enabled(&concat_in_loop::RULE)
    {
        concat_in_loop::check(checker, stmt_for);
    }
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    match call.func.as_ref() {
        Expr::Attribute(attr)
            if attr.attr.as_str() == "select"
                && checker.is_rule_enabled(&read_parquet_all_columns::RULE) =>
        {
            read_parquet_all_columns::check(checker, call, attr);
        }
        Expr::Attribute(attr)
            if matches!(
                attr.attr.as_str(),
                "read_table" | "ParquetDataset" | "filters_to_expression"
            ) && checker.is_rule_enabled(&parquet_null_comparison_filter::RULE) =>
        {
            parquet_null_comparison_filter::check(checker, call);
        }
        Expr::Name(_) if checker.is_rule_enabled(&parquet_null_comparison_filter::RULE) => {
            parquet_null_comparison_filter::check(checker, call);
        }
        _ => {}
    }
}
