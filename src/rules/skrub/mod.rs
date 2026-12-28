pub mod choose_log_nonpositive_low;
pub mod joiner_conflicting_keys;
pub mod minhash_murmur_with_minmax;
pub mod minhash_odd_components_minmax;
pub mod string_encoder_hashing_vocabulary;
pub mod unfitted_keep_subsampling;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &choose_log_nonpositive_low::RULE,
    &joiner_conflicting_keys::RULE,
    &minhash_murmur_with_minmax::RULE,
    &minhash_odd_components_minmax::RULE,
    &string_encoder_hashing_vocabulary::RULE,
    &unfitted_keep_subsampling::RULE,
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
        && matches!(
            attr.attr.as_str(),
            "make_learner" | "make_grid_search" | "make_randomized_search"
        )
    {
        unfitted_keep_subsampling::check(checker, call);
        return;
    }
    let Some(name) = imported_name(checker, &call.func) else {
        return;
    };
    match name {
        "StringEncoder" => string_encoder_hashing_vocabulary::check(checker, call),
        "MinHashEncoder" if is_true(call, "minmax_hash") => {
            minhash_murmur_with_minmax::check(checker, call);
            minhash_odd_components_minmax::check(checker, call);
        }
        "choose_int" | "choose_float" => choose_log_nonpositive_low::check(checker, call, name),
        "Joiner" | "AggJoiner" | "InterpolationJoiner" | "MultiAggJoiner" | "fuzzy_join" => {
            joiner_conflicting_keys::check(checker, call, name);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn is_true(call: &ExprCall, name: &str) -> bool {
    call.arguments
        .find_keyword(name)
        .is_some_and(|kw| kw.value.as_boolean_literal_expr().is_some_and(|b| b.value))
}

fn imported_name<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "skrub") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["skrub", .., name] => Some(name),
        _ => None,
    }
}

fn non_none<'a>(call: &'a ExprCall, name: &str) -> Option<&'a ruff_python_ast::Keyword> {
    call.arguments
        .find_keyword(name)
        .filter(|kw| !kw.value.is_none_literal_expr())
}
