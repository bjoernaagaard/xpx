pub mod ale_non_fixed_binning;
pub mod deprecated_get_feature_types;
pub mod deprecated_greedy_binning;
pub mod feature_effect_uncentered_plot;
pub mod find_regions_feature_conflict;
pub mod invalid_shap_backend;
pub mod mask_and_rule_conflict;
pub mod unseeded_random_state;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &ale_non_fixed_binning::RULE,
    &deprecated_get_feature_types::RULE,
    &deprecated_greedy_binning::RULE,
    &feature_effect_uncentered_plot::RULE,
    &find_regions_feature_conflict::RULE,
    &invalid_shap_backend::RULE,
    &mask_and_rule_conflict::RULE,
    &unseeded_random_state::RULE,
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
    deprecated_greedy_binning::check(checker, call);

    if let Expr::Attribute(attr) = call.func.as_ref() {
        match attr.attr.as_str() {
            "fit" => ale_non_fixed_binning::check(checker, call, attr),
            "plot" => {
                feature_effect_uncentered_plot::check(checker, call, attr);
                mask_and_rule_conflict::check(checker, call);
            }
            "eval" | "eval_heter" | "heter_score" | "importance" | "importances" | "payload" => {
                mask_and_rule_conflict::check(checker, call);
            }
            "find_regions" => find_regions_feature_conflict::check(checker, call),
            _ => {}
        }
    }

    match effector_member(checker, &call.func) {
        Some("get_feature_types") => deprecated_get_feature_types::check(checker, call),
        Some("ShapDP") => {
            invalid_shap_backend::check(checker, call);
            unseeded_random_state::check(checker, call);
        }
        Some("ALE" | "RHALE" | "PDP" | "DerPDP" | "FeatureEffect" | "explain") => {
            unseeded_random_state::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn effector_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "effector") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"effector"))
        .then(|| segments.last().copied())
        .flatten()
}

pub(crate) fn is_effector_ctor<'a>(checker: &Checker<'a>, expr: &'a Expr, names: &[&str]) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    effector_member(checker, &call.func).is_some_and(|member| names.contains(&member))
}

pub(crate) fn is_effector_instance<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    names: &[&str],
) -> bool {
    is_effector_ctor(checker, expr, names)
        || checker.all_assignments_match(expr, |rhs| is_effector_ctor(checker, rhs, names))
}
