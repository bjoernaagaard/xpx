pub mod arbitrary_outlier_capper_empty;
pub mod decision_tree_encoder_unseen_no_fill;
pub mod forecasting_nonpositive_periods;
pub mod quantiles_capping_invalid_fold;
pub mod smart_corr_missing_values_raise;
pub mod smart_corr_model_performance_no_estimator;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::Ranged;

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

pub(crate) fn feature_engine_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "feature_engine") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"feature_engine"))
        .then(|| segments.last().copied())
        .flatten()
}

pub(crate) fn is_string_literal(expr: &Expr, expected: &str) -> bool {
    matches!(expr, Expr::StringLiteral(lit) if lit.value.to_str() == expected)
}

pub(crate) fn set_keyword_edit(
    checker: &Checker<'_>,
    args: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    if let Some(kw) = args.find_keyword(name) {
        return Some(Edit::range_replacement(value.to_string(), kw.value.range()));
    }
    if args.args.iter().any(Expr::is_generator_expr)
        || checker.indexer().comment_ranges().intersects(args.range())
    {
        return None;
    }
    let tokens = checker.tokens().in_range(args.range());
    let rpar = tokens.last()?;
    if rpar.kind() != TokenKind::Rpar {
        return None;
    }
    let kw_text = format!("{name}={value}");
    if args.is_empty() {
        return Some(Edit::insertion(kw_text, rpar.start()));
    }
    let last_non_trivia = tokens[..tokens.len().saturating_sub(1)]
        .iter()
        .rev()
        .find(|t| !t.kind().is_trivia() && t.kind() != TokenKind::Comma)?;
    Some(Edit::insertion(
        format!(", {kw_text}"),
        last_non_trivia.end(),
    ))
}
