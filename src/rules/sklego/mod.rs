pub mod add_lags_positive;
pub mod column_capper_fraction;
pub mod dataset_frame_and_xy;
pub mod debug_pipeline_default_log;
pub mod decay_on_shuffled_rows;
pub mod decay_without_sample_weight;
use ruff_diagnostics::Edit;
use ruff_python_ast::{Arguments, token::TokenKind};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &add_lags_positive::RULE,
    &column_capper_fraction::RULE,
    &dataset_frame_and_xy::RULE,
    &debug_pipeline_default_log::RULE,
    &decay_on_shuffled_rows::RULE,
    &decay_without_sample_weight::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(name) = imported_name(checker, &call.func, "sklego") else {
        if checker.is_rule_enabled(&decay_on_shuffled_rows::RULE)
            && imported_name(checker, &call.func, "sklearn") == Some("train_test_split")
        {
            decay_on_shuffled_rows::check(checker, call);
        }
        return;
    };
    match name {
        "add_lags" if checker.is_rule_enabled(&add_lags_positive::RULE) => {
            add_lags_positive::check(checker, call);
        }
        "ColumnCapper" if checker.is_rule_enabled(&column_capper_fraction::RULE) => {
            column_capper_fraction::check(checker, call);
        }
        "load_penguins" | "load_arrests" | "load_chicken" | "load_abalone" | "load_heroes"
        | "load_hearts"
            if checker.is_rule_enabled(&dataset_frame_and_xy::RULE) =>
        {
            dataset_frame_and_xy::check(checker, call, name);
        }
        "DebugPipeline" | "make_debug_pipeline"
            if checker.is_rule_enabled(&debug_pipeline_default_log::RULE) =>
        {
            debug_pipeline_default_log::check(checker, call);
        }
        "DecayEstimator" if checker.is_rule_enabled(&decay_without_sample_weight::RULE) => {
            decay_without_sample_weight::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn imported_name<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    expr: &'a Expr,
    root: &str,
) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, root) {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        [module, .., name] if *module == root => Some(name),
        _ => None,
    }
}

fn append_keyword(checker: &Checker<'_>, args: &Arguments, keyword: &str) -> Option<Edit> {
    if matches!(args.args.as_ref(),[Expr::Generator(gen_expr)] if !gen_expr.parenthesized) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(args.range())
        .iter()
        .rev()
        .skip(1)
        .find(|token| !token.kind().is_trivia())?;
    let prefix = match last.kind() {
        TokenKind::Lpar => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{prefix}{keyword}"), last.end()))
}

fn model_name<'a, 'ast: 'a>(checker: &Checker<'ast>, call: &'a ExprCall) -> Option<&'a str> {
    imported_name(checker, &call.func, "sklearn")
        .or_else(|| imported_name(checker, &call.func, "sklego"))
}

fn is_pipeline(name: &str) -> bool {
    matches!(
        name,
        "make_pipeline" | "make_debug_pipeline" | "Pipeline" | "DebugPipeline"
    )
}
