pub mod after_validator_classmethod;
pub mod default_factory_later_field;

use ruff_python_ast::{Expr, Stmt};
use ruff_python_semantic::BindingId;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::ambiguous_class_binding;

pub const RULES: &[&RuleMeta] = &[
    &after_validator_classmethod::RULE,
    &default_factory_later_field::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    match stmt {
        Stmt::FunctionDef(func) if checker.is_rule_enabled(&after_validator_classmethod::RULE) => {
            after_validator_classmethod::check(checker, func);
        }
        Stmt::AnnAssign(field) if checker.is_rule_enabled(&default_factory_later_field::RULE) => {
            default_factory_later_field::check(checker, field);
        }
        _ => {}
    }
}

/// The caller checks the builtin symbol. An explicit import can shadow the
/// preloaded builtin, but must not have any other competing bindings.
fn explicit_builtin_binding(checker: &Checker<'_>, expr: &Expr) -> Option<BindingId> {
    let sem = checker.semantic();
    let head = expr_head_name(expr)?;
    let id = sem.resolve_name(head)?;
    let scope_id = sem.binding(id).scope;
    let scope = &sem.scopes[scope_id];
    if sem.lookup_symbol(&head.id).binding_id() != Some(id)
        || checker.is_shadowed_by_active_type_param(&head.id, Some(scope_id))
        || has_class_scope_name_collision(sem, &head.id)
        || ambiguous_class_binding(checker, expr)
        || scope.shadowed_binding(id).is_some_and(|prev| {
            !sem.binding(prev).kind.is_builtin() || scope.shadowed_binding(prev).is_some()
        })
    {
        return None;
    }
    checker
        .resolves_unambiguously_to_module(expr, "builtins")
        .then_some(id)
}
