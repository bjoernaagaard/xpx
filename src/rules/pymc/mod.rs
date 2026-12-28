pub mod deprecated_nuts_sampler_kwargs;
pub mod deprecated_return_inferencedata_false;
pub mod deprecated_root_namespace;
pub mod removed_data_container;
pub mod removed_sd_parameter;
pub mod single_chain_or_unchecked_convergence;
pub mod unseeded_sampling;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::Imported;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &deprecated_nuts_sampler_kwargs::RULE,
    &deprecated_return_inferencedata_false::RULE,
    &deprecated_root_namespace::RULE,
    &removed_data_container::RULE,
    &removed_sd_parameter::RULE,
    &single_chain_or_unchecked_convergence::RULE,
    &unseeded_sampling::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "pymc/deprecated-nuts-sampler-kwargs",
        FixSafety::Unsafe,
        "Passing external NUTS sampler backend options via `nuts=` requires PyMC 6.4+ and breaks PyMC 5.x, so the rename from `nuts_sampler_kwargs=` is marked unsafe.",
    ),
    (
        "pymc/deprecated-root-namespace",
        FixSafety::Mixed,
        "`pm.stats.compute_log_prior` requires PyMC 6.0 and `pm.pytensorf` requires PyMC 5.0+, so those rewrites are unsafe; `pm.math.*` and `pm.exceptions.*` exist across older PyMC versions and stay safe.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    removed_data_container::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(member) = pymc_member(checker, &call.func) {
        match member {
            "sample" => {
                deprecated_nuts_sampler_kwargs::check(checker, call);
                deprecated_return_inferencedata_false::check(checker, call);
                single_chain_or_unchecked_convergence::check(checker, call);
                unseeded_sampling::check(checker, call);
            }
            "sample_smc" => {
                deprecated_return_inferencedata_false::check(checker, call);
                single_chain_or_unchecked_convergence::check(checker, call);
                unseeded_sampling::check(checker, call);
            }
            "sample_prior_predictive" | "sample_posterior_predictive" => {
                deprecated_return_inferencedata_false::check(checker, call);
                unseeded_sampling::check(checker, call);
            }
            "find_MAP" => {
                deprecated_return_inferencedata_false::check(checker, call);
            }
            "fit" | "draw" => {
                unseeded_sampling::check(checker, call);
            }
            "Normal"
            | "HalfNormal"
            | "LogNormal"
            | "Lognormal"
            | "StudentT"
            | "TruncatedNormal"
            | "ZeroSumNormal"
            | "GaussianRandomWalk"
            | "MvGaussianRandomWalk"
            | "AR"
            | "SkewNormal"
            | "LogitNormal"
            | "ExGaussian"
            | "Rice"
            | "InverseGaussian" => {
                removed_sd_parameter::check(checker, call);
            }
            _ => {}
        }
    }
}

pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    deprecated_root_namespace::check(checker, attr);
    removed_data_container::check_attribute(checker, attr);
}

pub(crate) fn is_pymc_root_module(checker: &Checker<'_>, expr: &Expr) -> bool {
    checker.resolves_unambiguously_to_module(expr, "pymc")
        && has_consistent_import_target(checker, expr)
        && checker
            .semantic()
            .resolve_qualified_name(expr)
            .is_some_and(|qname| qname.segments() == ["pymc"])
}

pub(crate) fn pymc_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "pymc")
        || !has_consistent_import_target(checker, expr)
    {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"pymc"))
        .then(|| segments.last().copied())
        .flatten()
}

fn has_consistent_import_target(checker: &Checker<'_>, mut expr: &Expr) -> bool {
    while let Expr::Attribute(attr) = expr {
        expr = &attr.value;
    }
    let Expr::Name(root) = expr else {
        return false;
    };
    let semantic = checker.semantic();
    let Some(bid) = semantic.resolve_name(root) else {
        return false;
    };
    let binding = semantic.binding(bid);
    let Some(expected_imp) = binding.as_any_import() else {
        return false;
    };
    let expected = expected_imp.qualified_name();
    semantic.scopes[binding.scope]
        .get_all(root.id.as_str())
        .all(|id| {
            semantic
                .binding(id)
                .as_any_import()
                .is_some_and(|imp| imp.qualified_name() == expected)
        })
}
