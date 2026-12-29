pub mod cv_shuffled_time_series;
pub mod early_stop_on_test;
pub mod ineffective_max_quantile_batches;
pub mod quantile_eval_without_train_ref;
pub mod removed_gpu_hist;
pub mod reused_early_stopping_callback;

use ruff_python_ast::{CmpOp, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::{ScopeId, ScopeKind};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

mod dmatrix_rebuilt_for_predict;
mod native_predict_after_early_stopping;
mod removed_fit_keywords;
mod sample_weight_without_eval_weight;

pub const TYPED_RULES: &[&RuleMeta] = &[
    &dmatrix_rebuilt_for_predict::RULE,
    &native_predict_after_early_stopping::RULE,
    &removed_fit_keywords::RULE,
    &sample_weight_without_eval_weight::RULE,
];

#[cfg(feature = "typed")]
pub fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    match method.attr.as_str() {
        "fit" => {
            if checker.is_rule_enabled(&removed_fit_keywords::RULE) {
                removed_fit_keywords::check(checker, call, &method.value);
            }
            if checker.is_rule_enabled(&sample_weight_without_eval_weight::RULE) {
                sample_weight_without_eval_weight::check(checker, call);
            }
        }
        "predict" | "inplace_predict" if method.value.is_name_expr() => {
            if method.attr.as_str() == "predict"
                && checker.in_loop()
                && checker.is_rule_enabled(&dmatrix_rebuilt_for_predict::RULE)
            {
                dmatrix_rebuilt_for_predict::check(checker, call, &method.value);
            }
            if checker.is_rule_enabled(&native_predict_after_early_stopping::RULE) {
                native_predict_after_early_stopping::check(checker, call, method);
            }
        }
        _ => {}
    }
}

#[cfg(feature = "typed")]
fn estimator_evidence(checker: &Checker<'_>, model: &Expr) -> Option<crate::diagnostic::Evidence> {
    checker
        .facts()?
        .instance_evidence(model, "xgboost", |module, name| {
            module == "xgboost.sklearn" && XGB_ESTIMATORS.contains(&name)
        })
}

#[cfg(feature = "typed")]
fn native_booster<'a>(
    checker: &Checker<'a>,
    model: &'a Expr,
) -> Option<(&'a ExprCall, crate::diagnostic::Evidence)> {
    use crate::types::unique_reaching_call;
    let facts = checker.facts()?;
    let origin = unique_reaching_call(facts, model)?;
    if !is_xgboost_symbol(checker, &origin.func, "train")
        && !is_xgboost_symbol(checker, &origin.func, "Booster")
    {
        return None;
    }
    let evidence = facts.instance_evidence(model, "xgboost", |module, name| {
        module == "xgboost.core" && name == "Booster"
    })?;
    Some((origin, evidence))
}

pub const RULES: &[&RuleMeta] = &[
    &ineffective_max_quantile_batches::RULE,
    &removed_gpu_hist::RULE,
    &quantile_eval_without_train_ref::RULE,
    &reused_early_stopping_callback::RULE,
    &cv_shuffled_time_series::RULE,
    &early_stop_on_test::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

const XGB_ESTIMATORS: &[&str] = &[
    "XGBClassifier",
    "XGBRegressor",
    "XGBRanker",
    "XGBRFClassifier",
    "XGBRFRegressor",
    "XGBModel",
];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, _module: &'a ModModule) {
    if checker.is_rule_enabled(&cv_shuffled_time_series::RULE) {
        cv_shuffled_time_series::check(checker);
    }
}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    early_stop_on_test::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&ineffective_max_quantile_batches::RULE)
        && let Some(limit) = call.arguments.find_keyword("max_quantile_batches")
    {
        ineffective_max_quantile_batches::check(checker, call, limit);
    }
    if checker.is_rule_enabled(&removed_gpu_hist::RULE) {
        removed_gpu_hist::check(checker, call);
    }
    if is_xgboost_symbol(checker, &call.func, "train") {
        if checker.is_rule_enabled(&reused_early_stopping_callback::RULE) {
            reused_early_stopping_callback::check(checker, call);
        }
        if checker.is_rule_enabled(&quantile_eval_without_train_ref::RULE) {
            quantile_eval_without_train_ref::check(checker, call);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn is_xgboost_symbol(checker: &Checker<'_>, expr: &Expr, symbol: &str) -> bool {
    if !checker.resolves_unambiguously_to_module(expr, "xgboost") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(expr) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"xgboost") && segments.last() == Some(&symbol)
}

pub(crate) fn is_xgb_estimator_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "xgboost") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"xgboost")
        && segments
            .last()
            .is_some_and(|name| XGB_ESTIMATORS.contains(name))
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

fn append_option(
    checker: &Checker<'_>,
    call: &ExprCall,
    option: &str,
) -> Option<ruff_diagnostics::Edit> {
    use ruff_python_ast::token::TokenKind;
    let args = &call.arguments;
    if args.args.iter().any(Expr::is_generator_expr) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(args.range())
        .iter()
        .rev()
        .skip(1)
        .find(|token| !token.kind().is_trivia() && token.kind() != TokenKind::Comma)?;
    let prefix = if args.is_empty() { "" } else { ", " };
    Some(ruff_diagnostics::Edit::insertion(
        format!("{prefix}{option}"),
        last.end(),
    ))
}

fn sequence(expr: &Expr) -> &[Expr] {
    match expr {
        Expr::List(l) => &l.elts,
        Expr::Tuple(t) => &t.elts,
        _ => &[],
    }
}

fn previous<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    parent: Option<&'a Stmt>,
) -> Option<&'a Stmt> {
    use ruff_python_ast::traversal::{EnclosingSuite, suite};
    let block = match parent {
        Some(parent) => suite(stmt, parent)?,
        None => EnclosingSuite::new(checker.module_body(), stmt.into())?,
    };
    block.previous_sibling()
}

fn in_body(body: &[Stmt], call: &ExprCall) -> bool {
    body.first()
        .zip(body.last())
        .is_some_and(|(first, last)| first.start() <= call.start() && call.end() <= last.end())
}

// A guard runs in the scope that owns its statement, even when the guarded
// expression appears in a nested definition with shadowing parameters.
fn guard_scope(checker: &Checker<'_>, stmt: &Stmt) -> ScopeId {
    let semantic = checker.semantic();
    semantic
        .current_scope_ids()
        .find(|&id| match semantic.scopes[id].kind {
            ScopeKind::Function(f) => f.range().contains_range(stmt.range()),
            ScopeKind::Class(c) => c.range().contains_range(stmt.range()),
            _ => false,
        })
        .unwrap_or_else(ScopeId::global)
}

fn expected_failure(checker: &Checker<'_>, call: &ExprCall, exception: &str) -> bool {
    let matches_error = |e: &Expr| match exception {
        "ValueError" | "TypeError" => checker.semantic().match_builtin_expr(e, exception),
        _ => is_xgboost_symbol(checker, e, exception),
    };
    let catches = |e: &Expr| matches_error(e) || sequence(e).iter().any(matches_error);
    for stmt in checker.semantic().current_statements() {
        let expected = match stmt {
            Stmt::FunctionDef(f) if in_body(&f.body, call) => break,
            Stmt::Try(t) if in_body(&t.body, call) => checker.with_eval_scope(guard_scope(checker, stmt), || {
                t.handlers.iter().any(|handler| {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                    h.type_.as_deref().is_some_and(catches)
                })
            }),
            Stmt::With(w) => checker.with_eval_scope(guard_scope(checker, stmt), || w.items.iter().any(|item| {
                let Some(ctx) = item.context_expr.as_call_expr() else {
                    return false;
                };
                let raises = checker
                    .semantic()
                    .matches_qualified_name(&ctx.func, &["pytest", "raises"])
                    && checker.resolves_unambiguously_to_module(&ctx.func, "pytest");
                let assert_raises =
                    matches!(&*ctx.func, Expr::Attribute(a) if a.attr.as_str() == "assertRaises");
                ctx.end() < call.start() && (raises || assert_raises) && ctx.arguments.find_positional(0).is_some_and(catches)
            })),
            _ => false,
        };
        if expected {
            return true;
        }
    }
    false
}

fn is_quantile(checker: &Checker<'_>, ctor: &ExprCall) -> bool {
    is_xgboost_symbol(checker, &ctor.func, "QuantileDMatrix")
        || is_xgboost_symbol(checker, &ctor.func, "ExtMemQuantileDMatrix")
}

fn version_operand(expr: &Expr) -> &Expr {
    if let Expr::Call(call) = expr
        && let [value] = call.arguments.args.as_slice()
    {
        value
    } else {
        expr
    }
}

fn legacy_branch(checker: &Checker<'_>, call: &ExprCall, versions: &[&str]) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        let Stmt::If(branch) = stmt else {
            return false;
        };
        ruff_python_ast::stmt_if::if_elif_branches(branch).any(|arm| {
            if !in_body(arm.body, call) {
                return false;
            }
            let Some(test) = arm.test.as_compare_expr() else {
                return false;
            };
            let [lhs, rhs] = test.operands.as_ref() else {
                return false;
            };
            test.ops.as_ref() == [CmpOp::Lt]
                && version_operand(rhs)
                    .as_string_literal_expr()
                    .is_some_and(|s| versions.contains(&s.value.to_str()))
                && checker.with_eval_scope(guard_scope(checker, stmt), || {
                    is_xgboost_symbol(checker, version_operand(lhs), "__version__")
                })
        })
    })
}
