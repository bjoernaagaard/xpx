pub mod deprecated_alphas_param;
pub mod monotonic_constraints_conflict;
pub mod monotonic_constraints_without_formula;
pub mod removed_newton_cg_solver;
pub mod scale_predictors_without_intercept;
pub mod tweedie_invalid_power;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &deprecated_alphas_param::RULE,
    &monotonic_constraints_conflict::RULE,
    &monotonic_constraints_without_formula::RULE,
    &removed_newton_cg_solver::RULE,
    &scale_predictors_without_intercept::RULE,
    &tweedie_invalid_power::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    match glum_member(checker, &call.func) {
        Some("GeneralizedLinearRegressor") => {
            deprecated_alphas_param::check(checker, call);
            monotonic_constraints_conflict::check(checker, call);
            monotonic_constraints_without_formula::check(checker, call);
            removed_newton_cg_solver::check(checker, call);
            scale_predictors_without_intercept::check(checker, call);
        }
        Some("GeneralizedLinearRegressorCV") => {
            monotonic_constraints_conflict::check(checker, call);
            monotonic_constraints_without_formula::check(checker, call);
            removed_newton_cg_solver::check(checker, call);
            scale_predictors_without_intercept::check(checker, call);
        }
        Some("TweedieDistribution" | "TweedieLink") => {
            tweedie_invalid_power::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn glum_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "glum") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"glum"))
        .then(|| segments.last().copied())
        .flatten()
}
