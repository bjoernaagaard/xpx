pub mod dbscan_unnormalized_softdtw;
pub mod dtw_conflicting_constraints;
pub mod dtw_mismatched_constraint;
pub mod imputer_constant_missing_value;
pub mod kmeans_metric_params_mismatch;
pub mod kmeans_unseeded_random_state;
pub mod scaler_inverse_per_timeseries;
pub mod soft_dtw_negative_gamma;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &dbscan_unnormalized_softdtw::RULE,
    &dtw_conflicting_constraints::RULE,
    &dtw_mismatched_constraint::RULE,
    &imputer_constant_missing_value::RULE,
    &kmeans_metric_params_mismatch::RULE,
    &kmeans_unseeded_random_state::RULE,
    &scaler_inverse_per_timeseries::RULE,
    &soft_dtw_negative_gamma::RULE,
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
        && attr.attr.as_str() == "inverse_transform"
    {
        scaler_inverse_per_timeseries::check(checker, call, &attr.value);
        return;
    }
    let Some(name) = imported_name(checker, &call.func) else {
        return;
    };
    if matches!(
        name,
        "soft_dtw"
            | "soft_dtw_normalized"
            | "soft_dtw_alignment"
            | "cdist_soft_dtw"
            | "cdist_soft_dtw_normalized"
            | "SoftDTW"
            | "SoftDTWLossPyTorch"
            | "softdtw_barycenter"
    ) {
        soft_dtw_negative_gamma::check(checker, call);
    }
    match name {
        "TimeSeriesKMeans" | "KShape" | "KernelKMeans" => {
            if name == "TimeSeriesKMeans" {
                kmeans_metric_params_mismatch::check(checker, call);
            }
            kmeans_unseeded_random_state::check(checker, call, name);
        }
        "TimeSeriesImputer" => imputer_constant_missing_value::check(checker, call),
        "TimeSeriesDBSCAN" => dbscan_unnormalized_softdtw::check(checker, call),
        "dtw"
        | "dtw_path"
        | "dtw_path_from_metric"
        | "cdist_dtw"
        | "soft_dtw"
        | "soft_dtw_normalized"
        | "soft_dtw_alignment"
        | "cdist_soft_dtw"
        | "cdist_soft_dtw_normalized"
        | "lcss"
        | "lcss_path"
        | "lcss_path_from_metric"
        | "ctw"
        | "ctw_path"
        | "cdist_ctw"
        | "frechet"
        | "frechet_path"
        | "frechet_path_from_metric"
        | "cdist_frechet"
        | "compute_mask" => {
            dtw_conflicting_constraints::check(checker, call);
            dtw_mismatched_constraint::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn imported_name<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "tslearn") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["tslearn", .., name] => Some(name),
        _ => None,
    }
}

fn non_none<'a>(call: &'a ExprCall, name: &str) -> Option<&'a ruff_python_ast::Keyword> {
    call.arguments
        .find_keyword(name)
        .filter(|kw| !kw.value.is_none_literal_expr())
}
