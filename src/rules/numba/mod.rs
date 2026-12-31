pub mod prange_without_parallel;

use ruff_python_ast::Stmt;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&prange_without_parallel::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if let Stmt::For(for_stmt) = stmt
        && checker.is_rule_enabled(&prange_without_parallel::RULE)
    {
        prange_without_parallel::check(checker, for_stmt);
    }
}
