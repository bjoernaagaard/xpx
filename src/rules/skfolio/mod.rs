pub mod skfolio_cost_periodicity;
pub mod skfolio_cpcv_zero_purge;
pub mod skfolio_estimator_on_optimizer;
pub mod skfolio_fit_on_holdout;
pub mod skfolio_invalid_convex_bounds;
pub mod skfolio_string_enum_option;
pub mod skfolio_unseeded_estimator;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &skfolio_unseeded_estimator::RULE,
    &skfolio_string_enum_option::RULE,
    &skfolio_invalid_convex_bounds::RULE,
    &skfolio_estimator_on_optimizer::RULE,
    &skfolio_cpcv_zero_purge::RULE,
    &skfolio_cost_periodicity::RULE,
    &skfolio_fit_on_holdout::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

const SKFOLIO_OPTIMIZERS: &[&str] = &[
    "MeanRisk",
    "RiskBudgeting",
    "MaximumDiversification",
    "BenchmarkTracker",
    "DistributionallyRobustCVaR",
    "HierarchicalRiskParity",
    "SchurComplementary",
    "HierarchicalEqualRiskContribution",
    "NestedClustersOptimization",
    "StackingOptimization",
    "EqualWeighted",
    "InverseVolatility",
    "Random",
];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, _module: &'a ModModule) {
    if checker.is_rule_enabled(&skfolio_unseeded_estimator::RULE) {
        skfolio_unseeded_estimator::check_global_seed(checker);
    }
}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    skfolio_fit_on_holdout::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.resolves_unambiguously_to_module(&call.func, "skfolio") {
        return;
    }
    let Some(qualified) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["skfolio", .., name] = qualified.segments() else {
        return;
    };
    if checker.is_rule_enabled(&skfolio_unseeded_estimator::RULE) {
        skfolio_unseeded_estimator::check(checker, call, name);
    }
    if *name == "CombinatorialPurgedCV" && checker.is_rule_enabled(&skfolio_cpcv_zero_purge::RULE) {
        skfolio_cpcv_zero_purge::check(checker, call);
    }
    if matches!(
        *name,
        "Portfolio"
            | "MeanRisk"
            | "RiskBudgeting"
            | "MaximumDiversification"
            | "BenchmarkTracker"
            | "DistributionallyRobustCVaR"
    ) && checker.is_rule_enabled(&skfolio_cost_periodicity::RULE)
    {
        skfolio_cost_periodicity::check(checker, call, name);
    }
    if matches!(*name, "MeanRisk" | "RiskBudgeting") && !expected_exception(checker) {
        if checker.is_rule_enabled(&skfolio_string_enum_option::RULE) {
            skfolio_string_enum_option::check(checker, call, name);
        }
        if checker.is_rule_enabled(&skfolio_invalid_convex_bounds::RULE) {
            skfolio_invalid_convex_bounds::check(checker, call, name);
        }
        if checker.is_rule_enabled(&skfolio_estimator_on_optimizer::RULE) {
            skfolio_estimator_on_optimizer::check(checker, call);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn is_skfolio_optimizer_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "skfolio") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"skfolio")
        && segments
            .last()
            .is_some_and(|name| SKFOLIO_OPTIMIZERS.contains(name))
}

pub(crate) fn is_train_test_split_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "sklearn") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"sklearn") && segments.last() == Some(&"train_test_split")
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

fn number(expr: &Expr) -> Option<f64> {
    use ruff_python_ast::{Number, UnaryOp};
    let (sign, literal) = match expr {
        Expr::UnaryOp(op) if op.op == UnaryOp::USub => (-1.0, op.operand.as_ref()),
        Expr::UnaryOp(op) if op.op == UnaryOp::UAdd => (1.0, op.operand.as_ref()),
        _ => (1.0, expr),
    };
    match &literal.as_number_literal_expr()?.value {
        Number::Int(i) => Some(sign * f64::from(i.as_i32()?)),
        Number::Float(f) => Some(sign * f),
        Number::Complex { .. } => None,
    }
}

fn set_option(
    checker: &Checker<'_>,
    call: &ExprCall,
    existing: Option<&Expr>,
    name: &str,
    value: &str,
) -> Option<ruff_diagnostics::Edit> {
    use ruff_diagnostics::Edit;
    use ruff_python_ast::token::parenthesized_range;
    if let Some(expr) = existing {
        if checker.indexer().comment_ranges().intersects(expr.range()) {
            return None;
        }
        return Some(Edit::range_replacement(value.into(), expr.range()));
    }
    let args = &call.arguments;
    if let Some(keyword) = args.keywords.first() {
        return Some(Edit::insertion(
            format!("{name}={value}, "),
            keyword.start(),
        ));
    }
    if let Some(last) = args.args.last() {
        if last.is_generator_expr() {
            return None;
        }
        let range =
            parenthesized_range(last.into(), args.into(), checker.tokens()).unwrap_or(last.range());
        return Some(Edit::insertion(format!(", {name}={value}"), range.end()));
    }
    Some(Edit::insertion(
        format!("{name}={value}"),
        args.l_paren_range().end(),
    ))
}

fn expected_exception(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    for stmt in semantic.current_statements().skip(1) {
        let guarded = match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => break,
            Stmt::Try(t) => !t.handlers.is_empty(),
            Stmt::With(w) => w.items.iter().any(|item| {
                let Some(ctx) = item.context_expr.as_call_expr() else {
                    return false;
                };
                matches!(&*ctx.func, Expr::Attribute(a) if a.attr.as_str() == "assertRaises")
                    || (checker.resolves_unambiguously_to_module(&ctx.func, "pytest")
                        && semantic.resolve_qualified_name(&ctx.func).is_some_and(|q| {
                            matches!(q.segments(), ["pytest", "raises" | "warns"])
                        }))
            }),
            Stmt::If(branch) => ruff_python_ast::helpers::any_over_expr(&branch.test, |e| {
                matches!(e, Expr::Attribute(a) if a.attr.as_str() == "__version__")
                    || matches!(e, Expr::Call(c) if semantic.match_builtin_expr(&c.func, "hasattr"))
            }),
            _ => false,
        };
        if guarded {
            return true;
        }
    }
    false
}
