pub mod repeated_list_element;
pub mod repeated_mask;

use ruff_python_ast::Stmt;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&repeated_mask::RULE, &repeated_list_element::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    match stmt {
        Stmt::FunctionDef(func) if checker.is_rule_enabled(&repeated_mask::RULE) => {
            repeated_mask::check(checker, func);
        }
        Stmt::Return(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) => {
            repeated_list_element::check(checker, stmt);
        }
        _ => {}
    }
}
