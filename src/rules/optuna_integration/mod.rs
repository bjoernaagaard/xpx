pub mod deprecated_integration_classes;
pub mod lightgbm_tuner_deprecated_feature_args;
pub mod lightgbm_tuner_missing_valid_sets;

use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &deprecated_integration_classes::RULE,
    &lightgbm_tuner_deprecated_feature_args::RULE,
    &lightgbm_tuner_missing_valid_sets::RULE,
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
    if let Some(member) = integration_member(checker, &call.func) {
        deprecated_integration_classes::check(checker, call, member);
        match member {
            "LightGBMTuner" => {
                lightgbm_tuner_deprecated_feature_args::check(checker, call);
                lightgbm_tuner_missing_valid_sets::check(checker, call);
            }
            "LightGBMTunerCV" => {
                lightgbm_tuner_deprecated_feature_args::check(checker, call);
            }
            _ => {}
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn integration_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if checker.resolves_unambiguously_to_module(expr, "optuna_integration") {
        let qname = checker.semantic().resolve_qualified_name(expr)?;
        return match qname.segments() {
            ["optuna_integration", .., member] => Some(member),
            _ => None,
        };
    }
    if checker.resolves_unambiguously_to_module(expr, "optuna") {
        let qname = checker.semantic().resolve_qualified_name(expr)?;
        return match qname.segments() {
            ["optuna", "integration", .., member] => Some(member),
            _ => None,
        };
    }
    None
}

pub(crate) fn has_keyword_unpacking(args: &Arguments) -> bool {
    args.keywords.iter().any(|kw| kw.arg.is_none())
}
