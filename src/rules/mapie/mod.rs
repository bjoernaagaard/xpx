mod aci_without_infinite_bounds;
mod alpha_as_confidence_level;
mod calibrate_on_training_rows;
mod coverage_on_seen_rows;
mod deprecated_in_mapie;
mod predict_and_predict_interval;
mod predict_function_returns_labels;
mod prefit_estimator_not_fitted;
mod quantile_estimator_loss;
mod refit_per_confidence_level;
mod removed_in_mapie;
mod risk_control_method;
mod shuffled_time_series_split;
mod unseeded_resampling;
use ruff_python_ast::{AnyNodeRef, Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &aci_without_infinite_bounds::RULE,
    &alpha_as_confidence_level::RULE,
    &calibrate_on_training_rows::RULE,
    &coverage_on_seen_rows::RULE,
    &deprecated_in_mapie::RULE,
    &predict_and_predict_interval::RULE,
    &predict_function_returns_labels::RULE,
    &prefit_estimator_not_fitted::RULE,
    &quantile_estimator_loss::RULE,
    &refit_per_confidence_level::RULE,
    &removed_in_mapie::RULE,
    &risk_control_method::RULE,
    &shuffled_time_series_split::RULE,
    &unseeded_resampling::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "mapie/deprecated-in-mapie",
        FixSafety::Unsafe,
        "BinaryRisk and aggregate_point_predictions require MAPIE 1.4 and 1.4.1 respectively.",
    ),
    (
        "mapie/removed-in-mapie",
        FixSafety::Unsafe,
        "`numpy.typing` rewrites require NumPy 1.20/1.21+ (`mapie._typing` existed as a compatibility shim in MAPIE 0.3.x for older NumPy), so all fixes in this rule are unsafe.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if matches!(stmt, Stmt::ImportFrom(_) | Stmt::Import(_)) {
        check_migrations(checker, stmt.into());
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if matches!(expr, Expr::Call(_) | Expr::Attribute(_) | Expr::Name(_)) {
        check_migrations(checker, expr.into());
    }
}

// Imports have no expression node. Route them and expression variants through
// one hook, without revisiting calls or attributes in the specialized hooks.
fn check_migrations<'a>(checker: &mut Checker<'a>, node: AnyNodeRef<'a>) {
    if checker.is_rule_enabled(&removed_in_mapie::RULE) {
        removed_in_mapie::check(checker, node);
    }
    if checker.is_rule_enabled(&deprecated_in_mapie::RULE) {
        deprecated_in_mapie::check(checker, node);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let method = call.func.as_attribute_expr().map(|a| a.attr.as_str());
    match method {
        Some("predict") => {
            if checker.is_rule_enabled(&aci_without_infinite_bounds::RULE) {
                aci_without_infinite_bounds::check(checker, call);
            }
            if checker.is_rule_enabled(&predict_and_predict_interval::RULE) {
                predict_and_predict_interval::check(checker, call);
            }
        }
        Some("predict_interval" | "predict_set")
            if checker.is_rule_enabled(&coverage_on_seen_rows::RULE) =>
        {
            coverage_on_seen_rows::check(checker, call);
        }
        Some("fit" | "calibrate" | "conformalize")
            if checker.is_rule_enabled(&calibrate_on_training_rows::RULE) =>
        {
            calibrate_on_training_rows::check(checker, call);
        }
        _ => {}
    }
    if checker.is_rule_enabled(&alpha_as_confidence_level::RULE) {
        alpha_as_confidence_level::check(checker, call);
    }
    if checker.is_rule_enabled(&shuffled_time_series_split::RULE)
        && checker.semantic().current_statement().is_assign_stmt()
    {
        shuffled_time_series_split::check(checker, call);
    }
    let class = member(checker, &call.func);
    if (method == Some("fit")
        || matches!(
            class,
            Some(
                "SplitConformalRegressor"
                    | "SplitConformalClassifier"
                    | "ConditionalSplitConformalRegressor"
                    | "ConditionalSplitConformalClassifier"
                    | "ConformalizedQuantileRegressor"
            )
        ))
        && checker.is_rule_enabled(&prefit_estimator_not_fitted::RULE)
    {
        prefit_estimator_not_fitted::check(checker, call);
    }
    let Some(name) = class else {
        return;
    };
    if checker.in_loop() && checker.is_rule_enabled(&refit_per_confidence_level::RULE) {
        refit_per_confidence_level::check(checker, call);
    }
    if checker.is_rule_enabled(&unseeded_resampling::RULE) {
        unseeded_resampling::check(checker, call, name);
    }
    match name {
        "MultiLabelClassificationController" | "SemanticSegmentationController"
            if checker.is_rule_enabled(&risk_control_method::RULE) =>
        {
            risk_control_method::check(checker, call);
        }
        "ConformalizedQuantileRegressor" | "CrossConformalizedQuantileRegressor"
            if checker.is_rule_enabled(&quantile_estimator_loss::RULE) =>
        {
            quantile_estimator_loss::check(checker, call);
        }
        "BinaryClassificationController"
            if checker.is_rule_enabled(&predict_function_returns_labels::RULE) =>
        {
            predict_function_returns_labels::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "mapie") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["mapie", .., name] => Some(*name),
        _ => None,
    }
}

fn constructor(mut expr: &Expr) -> Option<&ExprCall> {
    loop {
        let call = expr.as_call_expr()?;
        if let Expr::Attribute(attr) = &*call.func
            && attr.value.is_call_expr()
            && matches!(
                attr.attr.as_str(),
                "fit"
                    | "conformalize"
                    | "fit_conformalize"
                    | "partial_fit"
                    | "update"
                    | "adapt_conformal_inference"
                    | "set_params"
            )
        {
            expr = &attr.value;
        } else {
            return Some(call);
        }
    }
}

fn keyword<'a>(call: &'a ExprCall, name: &str) -> Option<&'a Expr> {
    Some(&call.arguments.find_keyword(name)?.value)
}

fn has_unpacking(call: &ExprCall) -> bool {
    call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

fn methods<'a>(
    checker: &Checker<'a>,
    receiver: &Expr,
) -> impl Iterator<Item = (&'a str, &'a ExprCall)> {
    let semantic = checker.semantic();
    let binding_ids = receiver
        .as_name_expr()
        .and_then(|name| semantic.resolve_name(name))
        .into_iter();
    methods_on_bindings(checker, binding_ids)
}

fn scope_methods<'a>(
    checker: &Checker<'a>,
    receiver: &'a ruff_python_ast::ExprName,
) -> impl Iterator<Item = (&'a str, &'a ExprCall)> {
    let semantic = checker.semantic();
    let resolved = semantic.resolve_name(receiver).or_else(|| {
        matches!(
            semantic.current_scope().kind,
            ruff_python_semantic::ScopeKind::Function(_)
        )
        .then(|| semantic.current_scope().get(receiver.id.as_str()))
        .flatten()
    });
    let binding_ids = resolved.into_iter().flat_map(move |id| {
        let owning_scope = semantic.binding(id).scope;
        semantic.scopes[owning_scope].get_all(receiver.id.as_str())
    });
    methods_on_bindings(checker, binding_ids)
}

fn methods_on_bindings<'a>(
    checker: &Checker<'a>,
    binding_ids: impl Iterator<Item = ruff_python_semantic::BindingId>,
) -> impl Iterator<Item = (&'a str, &'a ExprCall)> {
    let semantic = checker.semantic();
    binding_ids
        .flat_map(|id| semantic.binding(id).references())
        .filter_map(move |id| {
            let reference = semantic.reference(id);
            if reference.scope_id() != semantic.scope_id {
                return None;
            }
            let parent = semantic.parent_expression_id(reference.expression_id()?)?;
            let attr = semantic.expression(parent)?.as_attribute_expr()?;
            let call = semantic
                .expression(semantic.parent_expression_id(parent)?)?
                .as_call_expr()?;
            std::ptr::eq(call.func.as_attribute_expr()?, attr).then_some((attr.attr.as_str(), call))
        })
}

fn leaf(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(n) => Some(n.id.as_str()),
        Expr::Attribute(a) => Some(a.attr.as_str()),
        _ => None,
    }
}

fn expected_to_raise(checker: &Checker<'_>) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        let Stmt::With(with) = stmt else {
            return false;
        };
        with.items.iter().any(|item| {
            let expr = &item.context_expr;
            let func = expr.as_call_expr().map_or(expr, |call| &call.func);
            matches!(
                leaf(func),
                Some(
                    "raises"
                        | "warns"
                        | "assertRaises"
                        | "assertRaisesRegex"
                        | "assertWarns"
                        | "assertWarnsRegex"
                )
            )
        })
    })
}

fn siblings<'a>(checker: &Checker<'a>) -> Option<ruff_python_ast::traversal::EnclosingSuite<'a>> {
    use ruff_python_ast::traversal::{EnclosingSuite, suite};
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    match semantic.current_statement_parent() {
        Some(parent) => suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    }
}

fn previous_calls(
    checker: &Checker<'_>,
    rows: &Expr,
    mut matches: impl FnMut(&Expr) -> bool,
) -> bool {
    use ruff_python_ast::helpers::any_over_expr;
    use ruff_text_size::Ranged;
    let Some(block) = siblings(checker) else {
        return false;
    };
    let semantic = checker.semantic();
    let before = semantic.current_statement().start();
    let start = rows
        .as_name_expr()
        .and_then(|name| semantic.resolve_name(name))
        .map(|id| semantic.binding(id))
        .filter(|binding| binding.scope == semantic.scope_id)
        .map(Ranged::start);
    let end = block.partition_point(|s| s.start() < before);
    for stmt in block[..end].iter().rev() {
        if start.is_some_and(|offset| stmt.start() <= offset) {
            break;
        }
        let value = match stmt {
            Stmt::Expr(e) => &e.value,
            Stmt::Assign(a) => &a.value,
            _ => continue,
        };
        if any_over_expr(value, &mut matches) {
            return true;
        }
    }
    false
}

// Follow one unpacked result through indexing and other expressions to its consumers.
fn assigned_calls<'a>(
    checker: &Checker<'a>,
    call: &ExprCall,
    index: usize,
) -> impl Iterator<Item = &'a ExprCall> {
    use ruff_text_size::Ranged;
    let semantic = checker.semantic();
    let target = semantic
        .current_statement()
        .as_assign_stmt()
        .filter(|a| a.value.range() == call.range())
        .and_then(|a| a.targets.first())
        .and_then(Expr::as_tuple_expr)
        .and_then(|tuple| tuple.elts.get(index))
        .and_then(Expr::as_name_expr);
    target
        .into_iter()
        .flat_map(move |name| {
            semantic
                .current_scope()
                .get_all(name.id.as_str())
                .map(|id| semantic.binding(id))
                .filter(move |binding| binding.range() == name.range())
        })
        .flat_map(ruff_python_semantic::Binding::references)
        .filter_map(move |id| {
            let reference = semantic.reference(id);
            (reference.scope_id() == semantic.scope_id)
                .then(|| reference.expression_id())
                .flatten()
        })
        .flat_map(move |id| semantic.expressions(id))
        .filter_map(Expr::as_call_expr)
}

fn instance<'a>(checker: &Checker<'a>, expr: &'a Expr, names: &[&str]) -> bool {
    let matches = |e: &'a Expr| {
        constructor(e)
            .and_then(|c| member(checker, &c.func))
            .is_some_and(|name| names.contains(&name))
    };
    matches(expr) || checker.all_assignments_match(expr, matches)
}

// Follow a simple factory whose final return is the fitted time-series model.
fn time_series<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if instance(checker, expr, &["TimeSeriesRegressor"]) {
        return true;
    }
    let semantic = checker.semantic();
    checker.all_assignments_match(expr, |rhs| {
        let Some(id) = rhs
            .as_call_expr()
            .and_then(|c| c.func.as_name_expr())
            .and_then(|n| semantic.only_binding(n))
        else {
            return false;
        };
        let Some(Stmt::FunctionDef(function)) = semantic.binding(id).statement(semantic) else {
            return false;
        };
        let Some(Stmt::Return(ret)) = function.body.last() else {
            return false;
        };
        let Some(value) = ret.value.as_deref() else {
            return false;
        };
        let returned = if let Expr::Name(name) = value {
            let Some(binding) = semantic.only_binding(name) else {
                return false;
            };
            let Some(Stmt::Assign(assign)) = semantic.binding(binding).statement(semantic) else {
                return false;
            };
            if !matches!(assign.targets.as_slice(), [Expr::Name(t)] if t.id == name.id) {
                return false;
            }
            &*assign.value
        } else {
            value
        };
        constructor(returned)
            .is_some_and(|c| is_mapie_name_in_own_scope(checker, &c.func, "TimeSeriesRegressor"))
    })
}

fn is_mapie_name_in_own_scope(checker: &Checker<'_>, expr: &Expr, target: &str) -> bool {
    use ruff_python_semantic::Imported;
    let semantic = checker.semantic();
    let mut parts: Vec<&str> = Vec::new();
    let mut cur = expr;
    while let Expr::Attribute(attr) = cur {
        parts.push(attr.attr.as_str());
        cur = &attr.value;
    }
    let Expr::Name(root) = cur else {
        return false;
    };
    let Some(bid) = semantic.resolve_name(root) else {
        return false;
    };
    let binding = semantic.binding(bid);
    if semantic.scopes[binding.scope].uses_star_imports()
        || semantic.rebinding_scopes(bid).is_some()
    {
        return false;
    }
    let Some(imp) = binding.as_any_import() else {
        return false;
    };
    let segs = imp.qualified_name().segments();
    if segs.first().copied() != Some("mapie") {
        return false;
    }
    parts.reverse();
    let last = parts.last().copied().or_else(|| segs.last().copied());
    last == Some(target)
}

fn string_keyword<'a>(call: &'a ExprCall, name: &str) -> Option<&'a str> {
    Some(
        keyword(call, name)?
            .as_string_literal_expr()?
            .value
            .to_str(),
    )
}
