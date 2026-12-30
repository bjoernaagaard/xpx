pub mod node_mutates_input;

use ruff_python_ast::ModModule;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&node_mutates_input::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, module: &'a ModModule) {
    node_mutates_input::check_module(checker, module);
}
