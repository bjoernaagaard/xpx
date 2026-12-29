pub mod bagging_without_frequency;
pub mod boost_round_overridden;
pub mod cv_regression_stratified;
pub mod early_stop_on_test;
pub mod lightgbm_manual_cv_loop;

use ruff_diagnostics::Edit;
use ruff_python_ast::{
    ArgOrKeyword, Arguments, Expr, ExprAttribute, ExprCall, ExprDict, ModModule, Stmt,
};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

mod dart_early_stopping;
mod deprecated_eval_set;
mod predict_disabled_shape_check;
mod removed_training_keyword;
mod sample_weight_without_eval_weight;

pub const TYPED_RULES: &[&RuleMeta] = &[
    &dart_early_stopping::RULE,
    &deprecated_eval_set::RULE,
    &predict_disabled_shape_check::RULE,
    &removed_training_keyword::RULE,
    &sample_weight_without_eval_weight::RULE,
];

#[cfg(feature = "typed")]
pub fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let method = call.func.as_attribute_expr();
    match method.map(|a| a.attr.as_str()) {
        Some("predict" | "predict_proba") => {
            if checker.is_rule_enabled(&predict_disabled_shape_check::RULE) {
                predict_disabled_shape_check::check(checker, call);
            }
            return;
        }
        Some("fit") => {
            if checker.is_rule_enabled(&deprecated_eval_set::RULE) {
                deprecated_eval_set::check(checker, call);
            }
            if checker.is_rule_enabled(&sample_weight_without_eval_weight::RULE) {
                sample_weight_without_eval_weight::check(checker, call);
            }
        }
        _ if !is_lightgbm_symbol(checker, &call.func, "train")
            && !is_lightgbm_symbol(checker, &call.func, "cv") =>
        {
            return;
        }
        _ => {}
    }
    if checker.is_rule_enabled(&dart_early_stopping::RULE) {
        dart_early_stopping::check(checker, call);
    }
    if checker.is_rule_enabled(&removed_training_keyword::RULE) {
        removed_training_keyword::check(checker, call);
    }
}

#[cfg(feature = "typed")]
fn estimator_evidence(checker: &Checker<'_>, model: &Expr) -> Option<crate::diagnostic::Evidence> {
    checker
        .facts()?
        .instance_evidence(model, "lightgbm", |module, name| {
            module == "lightgbm.sklearn" && LGBM_ESTIMATORS.contains(&name)
        })
}

#[cfg(feature = "typed")]
fn training_evidence(
    checker: &Checker<'_>,
    call: &ExprCall,
) -> Option<crate::diagnostic::Evidence> {
    use crate::diagnostic::{Evidence, Fact};
    use crate::types::{TypeEvidence, TypeProvider};
    if let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "fit"
    {
        return estimator_evidence(checker, &attr.value);
    }
    // Dispatch already resolved the imported train/cv symbol. Verify ty sees a
    // concrete callable too; cv's return type is a dictionary, not a booster.
    let facts = checker.facts()?;
    if !facts.is_known_callable(&call.func) || facts.provider().is_shadowed("lightgbm") {
        return None;
    }
    let evidence =
        TypeEvidence::matched_with(Vec::new(), facts.provider().display_type(&call.func), None);
    Some(Evidence::new(call.func.range(), Fact::Type(evidence)))
}

#[cfg(feature = "typed")]
fn targets_api(checker: &Checker<'_>, call: &ExprCall, minor: u64) -> bool {
    checker.targets_since("lightgbm", &[4, minor])
        && !checker.semantic().current_statements().any(|stmt| {
            let Stmt::If(branch) = stmt else { return false };
            ruff_python_ast::stmt_if::if_elif_branches(branch).any(|arm| {
                if !arm
                    .body
                    .iter()
                    .any(|s| s.range().contains_range(call.range()))
                {
                    return false;
                }
                let Expr::Call(test) = arm.test else {
                    return false;
                };
                let Expr::Attribute(method) = &*test.func else {
                    return false;
                };
                let [Expr::StringLiteral(prefix)] = test.arguments.args.as_slice() else {
                    return false;
                };
                method.attr.as_str() == "startswith"
                    && match prefix.value.to_str() {
                        "3." => true,
                        "4.0." | "4.1." | "4.2." | "4.3." | "4.4." | "4.5." => minor >= 6,
                        "4.6." => minor >= 7,
                        _ => false,
                    }
                    && checker.with_eval_scope(checker.guard_scope(stmt), || {
                        is_lightgbm_symbol(checker, &method.value, "__version__")
                    })
            })
        })
}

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
    if call
        .arguments
        .iter_source_order()
        .any(ArgOrKeyword::is_variadic)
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

pub(crate) fn is_lightgbm_symbol(checker: &Checker<'_>, expr: &Expr, symbol: &str) -> bool {
    if !checker.resolves_unambiguously_to_module(expr, "lightgbm") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(expr) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"lightgbm") && segments.last() == Some(&symbol)
}

pub(crate) fn is_lgbm_estimator_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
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

pub(crate) fn enclosing_block<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Option<&'a [Stmt]> {
    let target = stmt.range();
    let Some(parent) = checker.semantic().current_statements().nth(1) else {
        return Some(checker.module_body());
    };
    find_child_block(parent, target)
}

fn find_child_block(parent: &Stmt, target: TextRange) -> Option<&[Stmt]> {
    let contains = |body: &[Stmt]| body.iter().any(|s| s.range() == target);
    match parent {
        Stmt::FunctionDef(f) => contains(&f.body).then_some(f.body.as_slice()),
        Stmt::ClassDef(c) => contains(&c.body).then_some(c.body.as_slice()),
        Stmt::With(w) => contains(&w.body).then_some(w.body.as_slice()),
        Stmt::If(s) => {
            if contains(&s.body) {
                return Some(&s.body);
            }
            s.elif_else_clauses
                .iter()
                .find(|c| contains(&c.body))
                .map(|c| c.body.as_slice())
        }
        Stmt::For(s) => {
            if contains(&s.body) {
                Some(&s.body)
            } else if contains(&s.orelse) {
                Some(&s.orelse)
            } else {
                None
            }
        }
        Stmt::While(s) => {
            if contains(&s.body) {
                Some(&s.body)
            } else if contains(&s.orelse) {
                Some(&s.orelse)
            } else {
                None
            }
        }
        Stmt::Try(s) => {
            if contains(&s.body) {
                return Some(&s.body);
            }
            for handler in &s.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                if contains(&h.body) {
                    return Some(&h.body);
                }
            }
            if contains(&s.orelse) {
                return Some(&s.orelse);
            }
            contains(&s.finalbody).then_some(s.finalbody.as_slice())
        }
        Stmt::Match(s) => s
            .cases
            .iter()
            .find(|c| contains(&c.body))
            .map(|c| c.body.as_slice()),
        _ => None,
    }
}

pub(crate) fn find_prior_assignment<'a>(
    block: &'a [Stmt],
    before_idx: usize,
    name: &str,
) -> Option<&'a Expr> {
    for stmt in block[..before_idx].iter().rev() {
        match stmt {
            Stmt::Assign(assign)
                if assign.targets.len() == 1
                    && matches!(assign.targets[0], Expr::Name(ref n) if n.id.as_str() == name) =>
            {
                return Some(assign.value.as_ref());
            }
            Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(n) if n.id.as_str() == name) =>
            {
                return ann.value.as_deref();
            }
            _ if stmt_binds_name(stmt, name) => return None,
            _ => {}
        }
    }
    None
}

pub(crate) fn stmt_binds_name(stmt: &Stmt, name: &str) -> bool {
    match stmt {
        Stmt::Assign(a) => a.targets.iter().any(|t| expr_assigns_name(t, name)),
        Stmt::AnnAssign(a) => a.value.is_some() && expr_assigns_name(&a.target, name),
        Stmt::AugAssign(a) => expr_assigns_name(&a.target, name),
        Stmt::Delete(d) => d.targets.iter().any(|t| expr_assigns_name(t, name)),
        _ => false,
    }
}

fn expr_assigns_name(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(n) => n.id.as_str() == name,
        Expr::Tuple(t) => t.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::List(l) => l.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::Starred(s) => expr_assigns_name(&s.value, name),
        _ => false,
    }
}

fn params(call: &ExprCall) -> Option<&ExprDict> {
    call.arguments
        .find_argument_value("params", 0)?
        .as_dict_expr()
}

fn append_option(checker: &Checker<'_>, args: &Arguments, option: &str) -> Edit {
    if let Some(kw) = args.keywords.last() {
        return Edit::insertion(format!(", {option}"), kw.end());
    }
    if let Some(last) = args.args.last() {
        let range =
            ruff_python_ast::token::parenthesized_range(last.into(), args.into(), checker.tokens())
                .unwrap_or(last.range());
        return Edit::insertion(format!(", {option}"), range.end());
    }
    Edit::insertion(option.into(), args.l_paren_range().end())
}
