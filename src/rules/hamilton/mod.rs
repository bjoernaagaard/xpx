pub mod node_mutates_input;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&node_mutates_input::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, module: &'a ModModule) {
    node_mutates_input::check_module(checker, module);
}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(_checker: &mut Checker<'a>, _call: &'a ExprCall) {}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}
