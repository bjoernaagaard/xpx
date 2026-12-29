pub mod deprecated_var_seed;
pub mod glm_logged_exposure;
pub mod ols_ignored_weights;
pub mod removed_tsa_arguments;
pub mod rolling_fit_params_only;
pub mod statsmodels_formula_power_term;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

mod compare_f_test_robust_covariance;

pub const TYPED_RULES: &[&RuleMeta] = &[&compare_f_test_robust_covariance::RULE];

#[cfg(feature = "typed")]
pub fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&compare_f_test_robust_covariance::RULE)
        && let Expr::Attribute(method) = &*call.func
        && method.attr.as_str() == "compare_f_test"
    {
        compare_f_test_robust_covariance::check(checker, call, &method.value);
    }
}

pub const RULES: &[&RuleMeta] = &[
    &deprecated_var_seed::RULE,
    &glm_logged_exposure::RULE,
    &ols_ignored_weights::RULE,
    &removed_tsa_arguments::RULE,
    &rolling_fit_params_only::RULE,
    &statsmodels_formula_power_term::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[(
    "statsmodels/deprecated-var-seed",
    FixSafety::Unsafe,
    "`rng=` was introduced in statsmodels 0.15; renaming `seed=` to `rng=` raises TypeError on statsmodels < 0.15.",
)];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if attr.attr.as_str() == "params" {
        rolling_fit_params_only::check(checker, attr);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(callee) = statsmodels_callee(checker, &call.func) {
        match callee {
            StatsmodelsCallee::Function("OLS" | "ols") | StatsmodelsCallee::FromFormula("OLS") => {
                ols_ignored_weights::check(checker, call, callee);
                if matches!(
                    callee,
                    StatsmodelsCallee::Function("ols") | StatsmodelsCallee::FromFormula("OLS")
                ) {
                    statsmodels_formula_power_term::check(checker, call);
                }
            }
            StatsmodelsCallee::Function("GLM" | "glm") | StatsmodelsCallee::FromFormula("GLM") => {
                glm_logged_exposure::check(checker, call, callee);
            }
            StatsmodelsCallee::Function(
                name @ ("AutoReg" | "ar_select_order" | "grangercausalitytests" | "kpss"),
            ) => {
                removed_tsa_arguments::check(checker, call, name);
            }
            _ => {}
        }
        return;
    }

    if let Expr::Attribute(attr) = call.func.as_ref()
        && matches!(attr.attr.as_str(), "simulate_var" | "irf_errband_mc")
    {
        deprecated_var_seed::check(checker, call, attr);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsmodelsCallee<'a> {
    Function(&'a str),
    FromFormula(&'a str),
}

pub(crate) fn statsmodels_callee<'a>(
    checker: &Checker<'a>,
    func: &'a Expr,
) -> Option<StatsmodelsCallee<'a>> {
    if !checker.resolves_unambiguously_to_module(func, "statsmodels") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(func)?;
    match qualified.segments() {
        ["statsmodels", .., class, "from_formula"] => Some(StatsmodelsCallee::FromFormula(class)),
        ["statsmodels", .., name] => Some(StatsmodelsCallee::Function(name)),
        _ => None,
    }
}
