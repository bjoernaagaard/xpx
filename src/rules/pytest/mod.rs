pub mod wide_scope_instance_fixture;

use ruff_python_ast::Stmt;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&wide_scope_instance_fixture::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    if let Stmt::FunctionDef(func) = stmt
        && checker.is_rule_enabled(&wide_scope_instance_fixture::RULE)
    {
        wide_scope_instance_fixture::check(checker, func);
    }
}
