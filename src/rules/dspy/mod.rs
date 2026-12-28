pub mod cache_disabled_in_module;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&cache_disabled_in_module::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(member) = dspy_member(checker, &call.func)
        && matches!(member, "configure_cache" | "context")
    {
        cache_disabled_in_module::check(checker, call, member);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn dspy_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "dspy") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"dspy"))
        .then(|| segments.last().copied())
        .flatten()
}

pub(crate) fn is_inside_dspy_module(checker: &Checker<'_>) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        let Stmt::ClassDef(cls) = stmt else {
            return false;
        };
        cls.bases()
            .iter()
            .any(|base| dspy_member(checker, base) == Some("Module"))
    })
}
