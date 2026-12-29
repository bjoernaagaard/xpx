mod deprecated_in_skfolio;
mod removed_in_skfolio;
mod skfolio_base_hierarchical_check;
mod skfolio_factor_model_class;
mod skfolio_grid_search_vs_online;
mod skfolio_hierarchical_seriation;
mod skfolio_log_returns_in_optimizer;
mod skfolio_metadata_routing_setup;
mod skfolio_missing_fallback_in_cv;
mod skfolio_panel_inactive_policy;
mod skfolio_preselection_before_split;
mod skfolio_prices_not_returns;
mod skfolio_shuffled_returns_split;
mod skfolio_sklearn_cross_val_predict;
mod skfolio_unchecked_failed_portfolio;
mod skfolio_weight_drift_uncompounded;
#[cfg(feature = "typed")]
pub(super) mod typed;
#[cfg(feature = "typed")]
pub(crate) use typed::SkfolioState;

pub mod skfolio_cost_periodicity;
pub mod skfolio_cpcv_zero_purge;
pub mod skfolio_estimator_on_optimizer;
pub mod skfolio_fit_on_holdout;
pub mod skfolio_invalid_convex_bounds;
pub mod skfolio_string_enum_option;
pub mod skfolio_unseeded_estimator;

use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::{BindingId, Imported};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const TYPED_RULES: &[&RuleMeta] = &[
    &deprecated_in_skfolio::RULE,
    &removed_in_skfolio::RULE,
    &skfolio_base_hierarchical_check::RULE,
    &skfolio_factor_model_class::RULE,
    &skfolio_grid_search_vs_online::RULE,
    &skfolio_hierarchical_seriation::RULE,
    &skfolio_log_returns_in_optimizer::RULE,
    &skfolio_metadata_routing_setup::RULE,
    &skfolio_missing_fallback_in_cv::RULE,
    &skfolio_panel_inactive_policy::RULE,
    &skfolio_preselection_before_split::RULE,
    &skfolio_prices_not_returns::RULE,
    &skfolio_shuffled_returns_split::RULE,
    &skfolio_sklearn_cross_val_predict::RULE,
    &skfolio_unchecked_failed_portfolio::RULE,
    &skfolio_weight_drift_uncompounded::RULE,
];

pub const RULES: &[&RuleMeta] = &[
    &skfolio_unseeded_estimator::RULE,
    &skfolio_string_enum_option::RULE,
    &skfolio_invalid_convex_bounds::RULE,
    &skfolio_estimator_on_optimizer::RULE,
    &skfolio_cpcv_zero_purge::RULE,
    &skfolio_cost_periodicity::RULE,
    &skfolio_fit_on_holdout::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[
    (
        skfolio_grid_search_vs_online::RULE.id,
        "The sample uses a batch-only default prior and an estimator fallback, both incompatible with partial_fit.",
    ),
    (
        skfolio_log_returns_in_optimizer::RULE.id,
        "The sample uses a saved conversion; changing it would affect other consumers.",
    ),
];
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

// Follow import references once for NumPy seed evidence and the fixes that
// introduce names. Per-call import validation would rescan the entire file.
pub fn check_module<'a>(checker: &mut Checker<'a>, _module: &'a ModModule) {
    let seeds = checker.is_rule_enabled(&skfolio_unseeded_estimator::RULE);
    let enums = checker.is_rule_enabled(&skfolio_string_enum_option::RULE);
    let priors = checker.is_rule_enabled(&skfolio_estimator_on_optimizer::RULE);
    if !seeds && !enums && !priors {
        return;
    }
    let semantic = checker.semantic();
    let mut seeded = false;
    let mut calls = Vec::new();
    for binding in semantic.bindings.iter() {
        let Some(import) = binding.as_any_import() else {
            continue;
        };
        let [root @ ("numpy" | "skfolio"), ..] = import.qualified_name().segments() else {
            continue;
        };
        for id in binding.references() {
            let reference = semantic.reference(id);
            let Some(node) = reference.expression_id() else {
                continue;
            };
            let Some(call) = semantic
                .expressions(node)
                .skip(1)
                .find(|e| !e.is_attribute_expr())
                .and_then(Expr::as_call_expr)
            else {
                continue;
            };
            let scope = reference.scope_id();
            if !call.func.range().contains_range(reference.range())
                || !checker.with_eval_scope(scope, || {
                    checker.resolves_unambiguously_to_module(&call.func, root)
                })
            {
                continue;
            }
            if *root == "numpy" {
                seeded |= semantic.matches_qualified_name(&call.func, &["numpy", "random", "seed"]);
                continue;
            }
            let Some(qualified) = semantic.resolve_qualified_name(&call.func) else {
                continue;
            };
            let name = match qualified.segments() {
                ["skfolio", .., "Random"] if seeds => "Random",
                ["skfolio", .., "SyntheticData"] if seeds => "SyntheticData",
                ["skfolio", .., "MeanRisk"] if enums || priors => "MeanRisk",
                ["skfolio", .., "RiskBudgeting"] if enums || priors => "RiskBudgeting",
                _ => continue,
            };
            calls.push((call, scope, node, name));
        }
    }
    if calls.is_empty() {
        return;
    }
    let imports = fix_imports(checker);
    calls.sort_unstable_by_key(|(call, ..)| call.start());
    for (call, scope, node, name) in calls {
        let semantic = checker.semantic();
        let visible = imports.map(|(member, id)| {
            let id = id?;
            (semantic.binding(id).end() < call.start()
                && semantic
                    .lookup_symbol_in_scope(member, scope, false)
                    .binding_id()
                    == Some(id)
                && semantic
                    .scopes
                    .ancestor_ids(scope)
                    .take_while(|id| !id.is_global())
                    .all(|id| {
                        !semantic.scopes[id].has(member) && !semantic.scopes[id].uses_star_imports()
                    })
                && !semantic.statements(node).any(|stmt| match stmt {
                    Stmt::FunctionDef(f) => f.type_params.is_some(),
                    Stmt::ClassDef(c) => c.type_params.is_some(),
                    Stmt::TypeAlias(_) => true,
                    _ => false,
                }))
            .then_some(member)
        });
        match name {
            "Random" if seeded => {}
            "Random" | "SyntheticData" => {
                skfolio_unseeded_estimator::check(
                    checker,
                    call,
                    name,
                    visible.contains(&Some("VineCopula")),
                );
            }
            _ if checker.with_eval_scope(scope, || {
                expected_exception(checker, call, semantic.statements(node))
            }) => {}
            _ => {
                if enums {
                    skfolio_string_enum_option::check(checker, call, name, &visible);
                }
                if priors {
                    skfolio_estimator_on_optimizer::check(
                        checker,
                        call,
                        visible.contains(&Some("EmpiricalPrior")),
                    );
                }
            }
        }
    }
}

// Keep only unconditional, direct module imports. At module dispatch there is
// no active expression for the edit helper's current-scope validation.
fn fix_imports(checker: &Checker<'_>) -> [(&'static str, Option<BindingId>); 4] {
    let semantic = checker.semantic();
    let global = semantic.global_scope();
    // Destructured deletes and global declarations can escape the binding chain.
    let uncertain = global.uses_star_imports()
        || checker
            .tokens()
            .iter()
            .any(|token| matches!(token.kind(), TokenKind::Del | TokenKind::Global));
    [
        ("distribution", "VineCopula"),
        ("prior", "EmpiricalPrior"),
        ("measures", "RiskMeasure"),
        ("optimization", "ObjectiveFunction"),
    ]
    .map(|(module, name)| {
        let id = global.get(name).filter(|&id| {
            let binding = semantic.binding(id);
            let Some(import) = binding.as_any_import() else {
                return false;
            };
            let path = import.qualified_name().segments();
            !uncertain
                && !binding.is_alias()
                && global.shadowed_binding(id).is_none()
                && semantic.rebinding_scopes(id).is_none()
                && (path == ["skfolio", module, name]
                    || path == ["skfolio", "RiskMeasure"] && name == "RiskMeasure")
                && binding.statement(semantic).is_some_and(|stmt| {
                    checker
                        .module_body()
                        .binary_search_by_key(&stmt.start(), Ranged::start)
                        .is_ok()
                })
        });
        (name, id)
    })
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
    if checker.is_rule_enabled(&skfolio_unseeded_estimator::RULE)
        && !matches!(*name, "Random" | "SyntheticData")
    {
        skfolio_unseeded_estimator::check(checker, call, name, false);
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
    if matches!(*name, "MeanRisk" | "RiskBudgeting")
        && checker.is_rule_enabled(&skfolio_invalid_convex_bounds::RULE)
        && !expected_exception(checker, call, checker.semantic().current_statements())
    {
        skfolio_invalid_convex_bounds::check(checker, call, name);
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

fn expected_exception<'a>(
    checker: &Checker<'a>,
    site: &impl Ranged,
    statements: impl Iterator<Item = &'a Stmt>,
) -> bool {
    let semantic = checker.semantic();
    // Version conditions still determine whether a nested definition exists.
    // Outer exception handlers do not cover calls made later by its body.
    let mut deferred = false;
    for stmt in statements.skip(1) {
        let guarded = match stmt {
            Stmt::FunctionDef(f) => {
                deferred |= f.body.first().is_some_and(|first| first.start() <= site.start());
                continue;
            }
            Stmt::Try(t) if !deferred => !t.handlers.is_empty(),
            Stmt::With(w) if !deferred => w.items.iter().any(|item| {
                let Some(ctx) = item.context_expr.as_call_expr() else {
                    return false;
                };
                matches!(&*ctx.func, Expr::Attribute(a) if matches!(a.attr.as_str(), "assertRaises" | "assertRaisesRegex"))
                    || (checker.resolves_unambiguously_to_module(&ctx.func, "pytest")
                        && semantic.resolve_qualified_name(&ctx.func).is_some_and(|q| {
                            matches!(q.segments(), ["pytest", "raises" | "warns"])
                        }))
            }),
            Stmt::If(branch) => ruff_python_ast::stmt_if::if_elif_branches(branch).any(|arm| {
                arm.test.end() < site.start() && ruff_python_ast::helpers::any_over_expr(arm.test, |e| {
                    matches!(e, Expr::Attribute(a) if a.attr.as_str() == "__version__")
                        || matches!(e, Expr::Name(n) if n.id == "__version__")
                        || matches!(e, Expr::Call(c) if semantic.match_builtin_expr(&c.func, "hasattr"))
                })
            }),
            _ => false,
        };
        if guarded {
            return true;
        }
    }
    false
}
