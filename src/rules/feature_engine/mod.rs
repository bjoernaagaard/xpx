pub mod arbitrary_outlier_capper_empty;
pub mod decision_tree_encoder_unseen_no_fill;
pub mod forecasting_nonpositive_periods;
pub mod quantiles_capping_invalid_fold;
pub mod smart_corr_missing_values_raise;
pub mod smart_corr_model_performance_no_estimator;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &arbitrary_outlier_capper_empty::RULE,
    &decision_tree_encoder_unseen_no_fill::RULE,
    &forecasting_nonpositive_periods::RULE,
    &quantiles_capping_invalid_fold::RULE,
    &smart_corr_missing_values_raise::RULE,
    &smart_corr_model_performance_no_estimator::RULE,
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
    match feature_engine_member(checker, &call.func) {
        Some("ArbitraryOutlierCapper") => arbitrary_outlier_capper_empty::check(checker, call),
        Some("DecisionTreeEncoder") => decision_tree_encoder_unseen_no_fill::check(checker, call),
        Some(callee @ ("LagFeatures" | "WindowFeatures")) => {
            forecasting_nonpositive_periods::check(checker, call, callee);
        }
        Some("Winsorizer" | "OutlierTrimmer") => {
            quantiles_capping_invalid_fold::check(checker, call);
        }
        Some("SmartCorrelatedSelection") => {
            smart_corr_missing_values_raise::check(checker, call);
            smart_corr_model_performance_no_estimator::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn feature_engine_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "feature_engine") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"feature_engine"))
        .then(|| segments.last().copied())
        .flatten()
}

fn is_string_literal(expr: &Expr, expected: &str) -> bool {
    matches!(expr, Expr::StringLiteral(lit) if lit.value.to_str() == expected)
}
