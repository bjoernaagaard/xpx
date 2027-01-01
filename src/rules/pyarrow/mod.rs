pub mod parquet_null_comparison_filter;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&parquet_null_comparison_filter::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    match call.func.as_ref() {
        Expr::Attribute(attr)
            if !matches!(
                attr.attr.as_str(),
                "read_table" | "ParquetDataset" | "filters_to_expression"
            ) =>
        {
            return;
        }
        Expr::Attribute(_) | Expr::Name(_) => {}
        _ => return,
    }
    if checker.is_rule_enabled(&parquet_null_comparison_filter::RULE) {
        parquet_null_comparison_filter::check(checker, call);
    }
}
