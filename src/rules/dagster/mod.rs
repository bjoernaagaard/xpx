pub mod asset_context_isinstance_op_context;
pub mod deprecated_asset_selection_method;
pub mod deprecated_compute_kind;
pub mod env_var_in_configurable_resource;
pub mod superseded_freshness_api;

use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::{BindingKind, Imported, ResolvedReference, SemanticModel};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::ambiguous_class_binding;

const MAX_ATTR_REFS: usize = 4096;

pub const RULES: &[&RuleMeta] = &[
    &asset_context_isinstance_op_context::RULE,
    &deprecated_asset_selection_method::RULE,
    &deprecated_compute_kind::RULE,
    &env_var_in_configurable_resource::RULE,
    &superseded_freshness_api::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    if checker.is_rule_enabled(&asset_context_isinstance_op_context::RULE) {
        asset_context_isinstance_op_context::check(checker, call);
    }
    if checker.is_rule_enabled(&deprecated_asset_selection_method::RULE) {
        deprecated_asset_selection_method::check(checker, call);
    }
    if checker.is_rule_enabled(&deprecated_compute_kind::RULE) {
        deprecated_compute_kind::check(checker, call);
    }
    if checker.is_rule_enabled(&env_var_in_configurable_resource::RULE) {
        env_var_in_configurable_resource::check(checker, call);
    }
    if checker.is_rule_enabled(&superseded_freshness_api::RULE) {
        superseded_freshness_api::check(checker, call);
    }
}

pub(super) fn is_import(checker: &Checker<'_>, expr: &Expr, qn: &[&str]) -> bool {
    let sem = checker.semantic();
    sem.matches_qualified_name(expr, qn)
        && expr_head_name(expr)
            .zip(checker.eager_head_binding_scope(expr))
            .is_some_and(|(head, scope)| {
                !has_class_scope_name_collision(sem, &head.id)
                    && !ambiguous_class_binding(checker, expr)
                    && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
                    && checker.resolves_unambiguously_to_module(expr, qn[0])
            })
}

// Assigning `dg.Foo = other` or `setattr(dg, "Foo", other)` through any direct import alias
// mutates the module object and affects both attribute lookups and subsequent `from` imports.
pub(super) fn is_api(checker: &Checker<'_>, expr: &Expr, qn: &[&str]) -> bool {
    if !is_import(checker, expr, qn) {
        return false;
    }
    let sem = checker.semantic();
    let mut checked = 0usize;
    for binding in sem.bindings.iter() {
        let Some(import) = binding.as_any_import() else {
            continue;
        };
        let segments = import.qualified_name().segments();
        let prefix = if matches!(binding.kind, BindingKind::SubmoduleImport(_)) {
            &segments[..1.min(segments.len())]
        } else {
            segments
        };
        let Some(chain) = qn.strip_prefix(prefix) else {
            continue;
        };
        if chain.is_empty() {
            continue;
        }
        checked = checked.saturating_add(binding.references.len());
        if checked > MAX_ATTR_REFS
            || binding
                .references()
                .any(|id| reference_mutates_chain(sem, sem.reference(id), chain))
        {
            return false;
        }
    }
    true
}

fn reference_mutates_chain(
    sem: &SemanticModel<'_>,
    reference: &ResolvedReference,
    chain: &[&str],
) -> bool {
    let Some(node) = reference.expression_id() else {
        return false;
    };
    let mut parents = sem.expressions(node).skip(1);
    let mut prev_range = reference.range();
    for &attr_name in chain {
        match parents.next() {
            Some(Expr::Attribute(other))
                if other.value.range() == prev_range && other.attr.as_str() == attr_name =>
            {
                if !other.ctx.is_load() {
                    return true;
                }
                prev_range = other.range();
            }
            Some(Expr::Call(call)) => {
                return matches!(call.arguments.args.first(), Some(arg) if arg.range() == prev_range)
                    && matches!(
                        sem.resolve_builtin_symbol(&call.func),
                        Some("setattr" | "delattr")
                    )
                    && !matches!(
                        call.arguments.args.get(1),
                        Some(Expr::StringLiteral(key)) if key.value.to_str() != attr_name
                    );
            }
            _ => return false,
        }
    }
    false
}
