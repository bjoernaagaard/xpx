//! Same-file constructor and configuration proofs shared by the typed skfolio rules.

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::{
    SKFOLIO_OPTIMIZERS, deprecated_in_skfolio as deprecated, removed_in_skfolio as removed,
    skfolio_base_hierarchical_check as base, skfolio_factor_model_class as factor,
    skfolio_grid_search_vs_online as grid, skfolio_hierarchical_seriation as seriation,
    skfolio_log_returns_in_optimizer as log_returns, skfolio_metadata_routing_setup as routing,
    skfolio_missing_fallback_in_cv as fallback, skfolio_panel_inactive_policy as panel,
    skfolio_preselection_before_split as selection, skfolio_prices_not_returns as prices,
    skfolio_shuffled_returns_split as shuffled, skfolio_sklearn_cross_val_predict as predict,
    skfolio_unchecked_failed_portfolio as failed, skfolio_weight_drift_uncompounded as drift,
};
use crate::checker::{Checker, expr_head_name};
use crate::diagnostic::{Diagnostic, Evidence, Fact};
use crate::edits::{
    ImportTarget, has_continuation_on_range_lines, in_debug_field, resolve_or_import,
};
use crate::registry::RuleMeta;

pub(super) const CURRENT: &[u64] = &[1, 14, 4];

#[derive(Default)]
pub(crate) struct SkfolioState {
    writes: std::cell::RefCell<
        rustc_hash::FxHashMap<ruff_python_semantic::BindingId, Vec<ruff_text_size::TextSize>>,
    >,
    pub(super) routing: rustc_hash::FxHashMap<ruff_python_semantic::ScopeId, (TextRange, bool)>,
    pub(super) routing_anywhere: Option<bool>,
    pub(super) failures: rustc_hash::FxHashMap<Option<TextRange>, failed::FailureChecks>,
}

fn enabled(checker: &Checker<'_>, rule: &'static RuleMeta) -> bool {
    if !checker.is_rule_enabled(rule) {
        return false;
    }
    let removed = rule.id == removed::RULE.id;
    if let Some(target) = checker.config().targets.get("skfolio") {
        return rule
            .since(if removed { "1.0" } else { "1.14.4" })
            .active_at(target);
    }
    checker.targets_since("skfolio", if removed { &[1, 0] } else { CURRENT })
}

pub(crate) fn check_typed_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    match stmt {
        Stmt::Expr(_) if enabled(checker, &routing::RULE) => routing::record_setting(checker, stmt),
        Stmt::ImportFrom(import) if enabled(checker, &deprecated::RULE) => {
            deprecated::check_import(checker, import);
        }
        Stmt::ClassDef(class) if enabled(checker, &base::RULE) => base::check_class(checker, class),
        _ => {}
    }
}

pub(crate) fn check_typed_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if !attr.ctx.is_load() {
        return;
    }
    match attr.attr.as_str() {
        "annualized_factor" if enabled(checker, &deprecated::RULE) => {
            deprecated::check_attribute(checker, attr);
        }
        "k" | "sigma" if enabled(checker, &removed::RULE) => {
            removed::check_attribute(checker, attr);
        }
        "hierarchical_clustering_estimator_" if enabled(checker, &seriation::RULE) => {
            seriation::check_attribute(checker, attr);
        }
        "weights" | "returns" | "mean" | "sharpe_ratio" | "composition" | "cumulative_returns"
            if enabled(checker, &failed::RULE) =>
        {
            failed::check(checker, attr);
        }
        _ => {}
    }
}

pub(crate) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(method) = &*call.func {
        match method.attr.as_str() {
            "fit" | "partial_fit" | "predict" => check_model(checker, call, method),
            "split" if enabled(checker, &shuffled::RULE) => {
                shuffled::check_split(checker, call, &method.value);
            }
            "non_denominated_sort" if enabled(checker, &deprecated::RULE) => {
                deprecated::check_sort(checker, call, method);
            }
            _ => {}
        }
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    match qname.segments() {
        ["" | "builtins", "isinstance" | "issubclass"] if enabled(checker, &base::RULE) => {
            base::check(checker, call);
        }
        ["sklearn", "model_selection", "cross_val_predict"] if enabled(checker, &predict::RULE) => {
            predict::check(checker, call);
        }
        ["sklearn", "model_selection", "GridSearchCV"] => {
            if enabled(checker, &grid::RULE) {
                grid::check(checker, call);
            }
            if enabled(checker, &fallback::RULE) {
                fallback::check(checker, call);
            }
        }
        ["sklearn", "model_selection", "train_test_split"]
        | ["skfolio", "model_selection", "cross_val_predict"] => {
            let index = usize::from(qname.segments()[0] == "skfolio");
            if enabled(checker, &selection::RULE) {
                selection::check(checker, call, index);
            }
            if enabled(checker, &shuffled::RULE) {
                shuffled::check(checker, call, index);
            }
            if index == 1 && enabled(checker, &fallback::RULE) {
                fallback::check(checker, call);
            }
        }
        [
            "skfolio",
            "model_selection",
            "OnlineGridSearch" | "OnlineRandomizedSearch",
        ] if enabled(checker, &fallback::RULE) => fallback::check(checker, call),
        ["skfolio", .., name] => check_constructor(checker, call, name),
        _ => {}
    }
}

fn check_constructor<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    match name {
        "Portfolio" | "MultiPeriodPortfolio" | "ImpliedCovariance" | "non_denominated_sort" => {
            if enabled(checker, &deprecated::RULE) {
                deprecated::check(checker, call, name);
            }
            if matches!(name, "Portfolio" | "MultiPeriodPortfolio")
                && enabled(checker, &drift::RULE)
            {
                drift::check(checker, call, name);
            }
        }
        "WalkForward" | "EWMu" | "EWCovariance" | "UncertaintySet"
            if enabled(checker, &removed::RULE) =>
        {
            removed::check(checker, call, name);
        }
        "AssetPanel" | "Field2D" | "Field3D" | "FieldCategorical"
            if enabled(checker, &panel::RULE) =>
        {
            panel::check(checker, call, name);
        }
        "HierarchicalRiskParity" | "SchurComplementary" if enabled(checker, &seriation::RULE) => {
            seriation::check(checker, call);
        }
        _ => {}
    }
    if SKFOLIO_OPTIMIZERS.contains(&name) && enabled(checker, &factor::RULE) {
        factor::check(checker, call);
    }
}

fn check_model<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
    let model = &method.value;
    if method.attr.as_str() == "fit" && enabled(checker, &factor::RULE) {
        factor::check_fit(checker, call, model);
    }
    if method.attr.as_str() != "predict" {
        if enabled(checker, &routing::RULE) {
            routing::check(checker, call, model);
        }
        if enabled(checker, &panel::RULE) {
            panel::check_fit(checker, call, model);
        }
    }
    let Some(data) = call.arguments.find_argument_value("X", 0) else {
        return;
    };
    if enabled(checker, &prices::RULE) {
        prices::check(checker, data, model);
    }
    if enabled(checker, &log_returns::RULE) {
        log_returns::check(checker, call, data, model);
    }
}

pub(super) fn guarded(checker: &Checker<'_>, site: &impl Ranged) -> bool {
    super::expected_exception(checker, site, checker.semantic().current_statements())
}

/// Ruff resolves public aliases. Require ty to confirm the imported object is a
/// single class or function, not an unknown member of a shadow package.
pub(super) fn member<'a, 'src: 'a>(
    checker: &Checker<'src>,
    expr: &'a Expr,
    root: &str,
) -> Option<&'a str> {
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    let [library, .., name] = qualified.segments() else {
        return None;
    };
    if *library != root || !checker.resolves_unambiguously_to_module(expr, root) {
        return None;
    }
    let facts = checker.facts()?;
    (!facts.provider().is_shadowed(root)
        && facts.is_known_callable(expr)
        && !changed(checker, expr_head_name(expr)?))
    .then_some(*name)
}

pub(super) fn skfolio<'a, 'src: 'a>(checker: &Checker<'src>, func: &'a Expr) -> Option<&'a str> {
    member(checker, func, "skfolio")
}

/// Reaching definitions cover rebinding but not writes through a reference.
/// Inspect the references of this binding only; a different local with the same
/// spelling must not invalidate it.
fn changed(checker: &Checker<'_>, name: &ruff_python_ast::ExprName) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(name) else {
        return true;
    };
    let binding = semantic.binding(id);
    let Some(facts) = checker.facts() else {
        return true;
    };
    if let Some(
        stmt @ (Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Import(_) | Stmt::ImportFrom(_)),
    ) = binding.statement(semantic)
        && (matches!(stmt, Stmt::Assign(a) if a.targets.len() > 1)
            || (!crate::edits::is_unconditional_in_scope(checker, binding.scope, stmt)
                && !facts.dominates(stmt.range(), name.range())))
    {
        return true;
    }
    // An imported class can have thousands of calls. Visit its references
    // once, then test only potential writes against the use and enclosing loops.
    let mut cache = checker.skfolio.writes.borrow_mut();
    let writes = cache.entry(id).or_insert_with(|| {
        binding
            .references()
            .map(|id| semantic.reference(id))
            .filter(|reference| may_change(checker, reference, binding.as_any_import().is_some()))
            .map(Ranged::start)
            .collect()
    });
    if writes.is_empty() {
        return false;
    }
    let at = semantic
        .current_expression()
        .map_or_else(|| name.range(), Ranged::range);
    let runs_between = facts.runs_between(binding.range(), at);
    writes
        .iter()
        .copied()
        .any(|at| at != name.start() && runs_between(at))
}

fn may_change(
    checker: &Checker<'_>,
    reference: &ruff_python_semantic::ResolvedReference,
    imported: bool,
) -> bool {
    let semantic = checker.semantic();
    let Some(node) = reference.expression_id() else {
        return true;
    };
    // A second name can now write into the original estimator.
    if !imported {
        let value = match semantic.statements(node).next() {
            Some(Stmt::Assign(a)) => Some(a.value.as_ref()),
            Some(Stmt::AnnAssign(a)) => a.value.as_deref(),
            _ => None,
        };
        if value.is_some_and(|rhs| rhs.range() == reference.range()) {
            return true;
        }
    }
    // Stop at the call: writes to Portfolio().weights are not writes
    // to the imported class itself.
    for expr in semantic.expressions(node).skip(1) {
        match expr {
            Expr::Attribute(attr) => {
                if !attr.ctx.is_load()
                    || matches!(
                        attr.attr.as_str(),
                        "set_params" | "set_fit_request" | "__setitem__" | "__setattr__" | "update"
                    )
                {
                    return true;
                }
            }
            Expr::Subscript(sub) if sub.ctx.is_load() => {}
            Expr::Subscript(_) => return true,
            Expr::Call(call) => {
                if imported
                    || !call
                        .arguments
                        .iter_source_order()
                        .any(|arg| arg.value().range() == reference.range())
                {
                    return semantic.match_builtin_expr(&call.func, "setattr")
                        || semantic.match_builtin_expr(&call.func, "delattr")
                        || call.arguments.find_keyword("inplace").is_some();
                }
                // A helper can reconfigure an estimator through an argument.
                // Keep recognized consumers such as CV and splits as reads.
                return !matches!(
                    semantic
                        .resolve_qualified_name(&call.func)
                        .as_ref()
                        .map(ruff_python_ast::name::QualifiedName::segments),
                    Some(
                        ["sklearn" | "skfolio", ..]
                            | ["" | "builtins", "isinstance" | "issubclass"]
                    )
                ) && !call.func.as_attribute_expr().is_some_and(|method| {
                    matches!(
                        method.attr.as_str(),
                        "fit" | "partial_fit" | "predict" | "split" | "fit_transform"
                    )
                });
            }
            _ => break,
        }
    }

    false
}

pub(super) fn origin<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    // A prior captured by a saved optimizer may have changed after construction.
    let at = checker
        .semantic()
        .current_expression()
        .map_or_else(|| expr.range(), Ranged::range);
    let call = checker.facts()?.unchanged_call(expr, at, |_| true)?;
    if let Expr::Name(name) = expr
        && (call.end() > name.start() || changed(checker, name))
    {
        return None;
    }
    Some(call)
}

pub(super) fn keyword<'a>(call: &'a ExprCall, name: &str) -> Option<&'a Expr> {
    call.arguments.find_keyword(name).map(|k| &k.value)
}

pub(super) fn boolean(call: &ExprCall, name: &str) -> Option<bool> {
    Some(keyword(call, name)?.as_boolean_literal_expr()?.value)
}

pub(super) fn has_layout(checker: &Checker<'_>, range: TextRange) -> bool {
    checker.indexer().comment_ranges().intersects(range)
        || has_continuation_on_range_lines(checker, range)
}

pub(super) fn is_prices(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(
        skfolio(checker, &call.func),
        Some("load_sp500_dataset" | "load_ftse100_dataset" | "load_nasdaq_dataset")
    )
}

/// Record the inferred callable at its use site, never a range in a stub.
pub(super) fn evidence(checker: &Checker<'_>, func: &Expr) -> Evidence {
    let provider = checker
        .facts()
        .expect("typed skfolio dispatch requires file facts")
        .provider();
    let note = checker
        .semantic()
        .resolve_qualified_name(func)
        .map(|name| name.to_string());
    Evidence::new(
        func.range(),
        Fact::Type(provider.callable_evidence(func, note)),
    )
}

pub(super) fn diagnostic(
    checker: &Checker<'_>,
    rule: &'static RuleMeta,
    range: TextRange,
    message: &str,
    func: &Expr,
) -> Diagnostic {
    let mut report = checker.diagnostic(rule, range, message);
    report.evidence.push(evidence(checker, func));
    report
}

/// Accept an optimizer class, a constructor, or an unambiguous nominal instance
/// (including annotated parameters). Configuration-dependent rules additionally
/// require a unique reaching constructor.
pub(super) fn optimizer(checker: &Checker<'_>, model: &Expr) -> Option<Evidence> {
    let func = model.as_call_expr().map_or(model, |call| &call.func);
    if skfolio(checker, func).is_some_and(|name| SKFOLIO_OPTIMIZERS.contains(&name)) {
        return Some(evidence(checker, func));
    }
    if let Some(head) = expr_head_name(func)
        && changed(checker, head)
    {
        return None;
    }
    checker
        .facts()?
        .instance_evidence(model, "skfolio", |module, name| {
            module.starts_with("skfolio.optimization") && SKFOLIO_OPTIMIZERS.contains(&name)
        })
}

/// Debug fields and template strings expose the edited text at runtime.
pub(super) fn migration(checker: &Checker<'_>, edit: Edit) -> Fix {
    if in_debug_field(checker, edit.range()) {
        Fix::unsafe_edit(edit)
    } else {
        Fix::safe_edit(edit)
    }
}

pub(super) fn import_fix(
    checker: &Checker<'_>,
    module: &str,
    member: &str,
    edit: Edit,
) -> Option<Fix> {
    let (_, import) = resolve_or_import(
        checker,
        ImportTarget::Member { module, member },
        edit.start(),
    )?;
    Some(Fix::unsafe_edits(edit, import))
}
