pub mod blackbox_background_from_test;
pub mod ebm_invalid_interactions;
pub mod ebm_invalid_monotonize_args;
pub mod ebm_monotonize_with_interactions;
pub mod ebm_unseeded_random_state;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &blackbox_background_from_test::RULE,
    &ebm_invalid_interactions::RULE,
    &ebm_invalid_monotonize_args::RULE,
    &ebm_monotonize_with_interactions::RULE,
    &ebm_unseeded_random_state::RULE,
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
    if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "monotonize"
    {
        ebm_invalid_monotonize_args::check(checker, call, attr);
        ebm_monotonize_with_interactions::check(checker, call, attr);
        return;
    }

    match interpret_member(checker, &call.func) {
        Some("LimeTabular" | "ShapKernel" | "MorrisSensitivity" | "PartialDependence") => {
            blackbox_background_from_test::check(checker, call);
        }
        Some("ExplainableBoostingClassifier" | "ExplainableBoostingRegressor") => {
            ebm_invalid_interactions::check(checker, call);
            ebm_unseeded_random_state::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn interpret_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "interpret") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"interpret"))
        .then(|| segments.last().copied())
        .flatten()
}
