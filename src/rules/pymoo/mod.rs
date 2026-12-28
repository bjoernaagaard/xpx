mod removed_in_pymoo;
mod removed_modules;
mod removed_names;

use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{ExceptHandler, Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&removed_in_pymoo::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&removed_in_pymoo::RULE) {
        removed_in_pymoo::check_import(checker, stmt);
    }
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&removed_in_pymoo::RULE) {
        removed_in_pymoo::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// Returns `true` if the current node is in code that supports several `pymoo` versions, or that
/// expects an error.
fn in_compat_code(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(|stmt| match stmt {
            Stmt::If(branch) => {
                let test = checker.slice(&*branch.test);
                ["__version__", "parse_version", "pymoo_version", "PYMOO"]
                    .iter()
                    .any(|marker| test.contains(marker))
            }
            Stmt::Try(block) if !block.is_star => block.handlers.iter().any(|handler| {
                let ExceptHandler::ExceptHandler(handler) = handler;
                handler
                    .type_
                    .as_deref()
                    .is_none_or(|caught| mentions(caught, is_compat_exception))
            }),
            Stmt::With(block) => block
                .items
                .iter()
                .any(|item| mentions(&item.context_expr, is_error_check)),
            _ => false,
        })
}

fn mentions(expr: &Expr, pred: fn(&str) -> bool) -> bool {
    any_over_expr(expr, |expr| match expr {
        Expr::Name(name) => pred(name.id.as_str()),
        Expr::Attribute(attr) => pred(attr.attr.as_str()),
        _ => false,
    })
}

// The spec has no word boundary here, so `BaseException` counts as `Exception`.
fn is_compat_exception(name: &str) -> bool {
    [
        "ImportError",
        "ModuleNotFoundError",
        "AttributeError",
        "TypeError",
        "ValueError",
        "Exception",
    ]
    .iter()
    .any(|caught| name.contains(caught))
}

fn is_error_check(name: &str) -> bool {
    matches!(
        name,
        "raises"
            | "warns"
            | "assertRaises"
            | "assertRaisesRegex"
            | "assertWarns"
            | "assertWarnsRegex"
    )
}
