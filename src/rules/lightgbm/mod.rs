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
