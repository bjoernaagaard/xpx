pub mod after_validator_classmethod;

use ruff_python_ast::Stmt;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&after_validator_classmethod::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if let Stmt::FunctionDef(func) = stmt
        && checker.is_rule_enabled(&after_validator_classmethod::RULE)
    {
        after_validator_classmethod::check(checker, func);
    }
}
