mod fitted_values_without_fitted;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&fitted_values_without_fitted::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&fitted_values_without_fitted::RULE)
        && call.arguments.is_empty()
        && let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "forecast_fitted_values"
    {
        fitted_values_without_fitted::check(checker, call, &attr.value);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// Both Nixtla contracts require a direct call in the same suite as its predecessor.
pub(crate) fn previous_statement<'a>(checker: &Checker<'a>) -> Option<&'a Stmt> {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    if semantic.current_expression_parent().is_some()
        || !matches!(
            stmt,
            Stmt::Expr(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Return(_)
        )
    {
        return None;
    }
    crate::rules::pandas::enclosing_suite(checker, stmt, semantic.current_statement_id()?)?
        .previous_sibling()
}
