pub mod decompose_custom_missing_functional;
pub mod diagnostics_on_training_rows;
pub mod invalid_functional_or_level;
pub mod unseeded_stochastic_diagnostics;
pub mod weights_keyword_argument;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &decompose_custom_missing_functional::RULE,
    &diagnostics_on_training_rows::RULE,
    &invalid_functional_or_level::RULE,
    &unseeded_stochastic_diagnostics::RULE,
    &weights_keyword_argument::RULE,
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
    let Some(name) = imported_name(checker, &call.func) else {
        return;
    };
    match name {
        "decompose" => {
            decompose_custom_missing_functional::check(checker, call);
            diagnostics_on_training_rows::check(checker, call, name);
            invalid_functional_or_level::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        "plot_murphy_diagram" | "compute_bias" | "plot_bias" | "plot_reliability_diagram" => {
            diagnostics_on_training_rows::check(checker, call, name);
            invalid_functional_or_level::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        "ElementaryScore"
        | "identification_function"
        | "PinballLoss"
        | "HomogeneousQuantileScore"
        | "HomogeneousExpectileScore" => {
            invalid_functional_or_level::check(checker, call, name);
        }
        "compute_marginal"
        | "plot_marginal"
        | "compute_permutation_importance"
        | "plot_permutation_importance" => {
            diagnostics_on_training_rows::check(checker, call, name);
            unseeded_stochastic_diagnostics::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        "compute_partial_dependence" => {
            unseeded_stochastic_diagnostics::check(checker, call, name);
            weights_keyword_argument::check(checker, call, name);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn imported_name<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "model_diagnostics") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["model_diagnostics", .., name] => Some(name),
        _ => None,
    }
}
