pub mod absorb_not_categorical;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

pub const RULES: &[&RuleMeta] = &[&absorb_not_categorical::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(name) = linearmodels_callable(checker, call) else {
        return;
    };
    absorb_not_categorical::check(checker, call, name);
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// The unqualified name of the class or function of `linearmodels` that `call` calls.
fn linearmodels_callable<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(&call.func, "linearmodels") {
        return None;
    }
    let qualified_name = checker.semantic().resolve_qualified_name(&call.func)?;
    match qualified_name.segments() {
        ["linearmodels", .., name] => Some(name),
        _ => None,
    }
}
