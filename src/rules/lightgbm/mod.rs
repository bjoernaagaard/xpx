pub mod bagging_without_frequency;
pub mod boost_round_overridden;
pub mod cv_regression_stratified;
pub mod early_stop_on_test;
pub mod lightgbm_manual_cv_loop;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprDict, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::lists_every_argument;

pub const RULES: &[&RuleMeta] = &[
    &lightgbm_manual_cv_loop::RULE,
    &bagging_without_frequency::RULE,
    &boost_round_overridden::RULE,
    &cv_regression_stratified::RULE,
    &early_stop_on_test::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[(
    "lightgbm/lightgbm-manual-cv-loop",
    "The legacy structural plan requires choosing how to combine per-fold datasets, metrics and returned models.",
)];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

const LGBM_ESTIMATORS: &[&str] = &["LGBMClassifier", "LGBMRegressor", "LGBMRanker", "LGBMModel"];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    early_stop_on_test::check_stmt(checker, stmt);
    if let Stmt::For(loop_stmt) = stmt
        && checker.is_rule_enabled(&lightgbm_manual_cv_loop::RULE)
    {
        lightgbm_manual_cv_loop::check(checker, loop_stmt);
    }
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !lists_every_argument(&call.arguments)
        || !checker.resolves_unambiguously_to_module(&call.func, "lightgbm")
    {
        return;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let member = match name.segments() {
        ["lightgbm", member] | ["lightgbm", "engine", member @ ("train" | "cv")] => member,
        ["lightgbm", "sklearn", member] if LGBM_ESTIMATORS.contains(member) => member,
        _ => return,
    };
    if matches!(*member, "train" | "cv") && checker.is_rule_enabled(&boost_round_overridden::RULE) {
        boost_round_overridden::check(checker, call);
    }
    if checker.is_rule_enabled(&bagging_without_frequency::RULE) {
        bagging_without_frequency::check(checker, call, member);
    }
    if *member == "cv" && checker.is_rule_enabled(&cv_regression_stratified::RULE) {
        cv_regression_stratified::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn is_lightgbm_symbol(checker: &Checker<'_>, expr: &Expr, symbol: &str) -> bool {
    if !checker.resolves_unambiguously_to_module(expr, "lightgbm") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(expr) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"lightgbm") && segments.last() == Some(&symbol)
}

fn is_lgbm_estimator_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "lightgbm") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"lightgbm")
        && segments
            .last()
            .is_some_and(|name| LGBM_ESTIMATORS.contains(name))
}

fn params(call: &ExprCall) -> Option<&ExprDict> {
    call.arguments
        .find_argument_value("params", 0)?
        .as_dict_expr()
}
