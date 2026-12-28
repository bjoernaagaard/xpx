pub mod boxcox_guerrero_without_season_length;
pub mod indptr_missing_zero;
pub mod local_robust_invalid_scale;

use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Number, Stmt, UnaryOp};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &boxcox_guerrero_without_season_length::RULE,
    &indptr_missing_zero::RULE,
    &local_robust_invalid_scale::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(name) = coreforecast_callable(checker, &call.func) else {
        return;
    };
    match name {
        "LocalBoxCoxScaler" => boxcox_guerrero_without_season_length::check(checker, call),
        "GroupedArray" => indptr_missing_zero::check(checker, call),
        "LocalRobustScaler" => local_robust_invalid_scale::check(checker, call),
        _ => {}
    }
}

pub(crate) fn coreforecast_callable<'a>(checker: &Checker<'a>, func: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(func, "coreforecast") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(func)?;
    match qualified.segments() {
        ["coreforecast", .., name] => Some(name),
        _ => None,
    }
}

pub(crate) fn has_unpacking(arguments: &Arguments) -> bool {
    arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

pub(crate) fn is_nonpositive_int_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => matches!(&num.value, Number::Int(v) if v.as_i64() == Some(0)),
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::USub) => true,
        _ => false,
    }
}
