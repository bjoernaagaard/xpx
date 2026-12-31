pub mod list_then_sort;
pub mod repeated_list_element;
pub mod repeated_mask;

use ruff_python_ast::Stmt;
use ruff_python_semantic::{Scope, ScopeId, SemanticModel};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &repeated_mask::RULE,
    &repeated_list_element::RULE,
    &list_then_sort::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    match stmt {
        Stmt::FunctionDef(func) if checker.is_rule_enabled(&repeated_mask::RULE) => {
            repeated_mask::check(checker, func);
        }
        Stmt::Return(ret) => {
            repeated_list_element::check(checker, stmt);
            list_then_sort::check(checker, ret);
        }
        Stmt::Assign(_) | Stmt::AnnAssign(_) => repeated_list_element::check(checker, stmt),
        _ => {}
    }
}

pub(super) fn has_class_private_collision(sem: &SemanticModel<'_>, name: &str) -> bool {
    name.starts_with('_') && name.contains("__") && sem.current_scopes().any(|s| s.kind.is_class())
}

pub(super) fn is_unshadowed_builtin(checker: &Checker<'_>, name: &str) -> bool {
    let sem = checker.semantic();
    sem.has_builtin_binding(name)
        && !checker.is_shadowed_by_active_type_param(name, None)
        && !sem.current_scopes().any(Scope::uses_star_imports)
        && !sem
            .current_scopes()
            .filter(|s| !s.kind.is_class())
            .flat_map(|s| s.get_all(name))
            .any(|bid| !sem.binding(bid).kind.is_builtin())
        && !checker.externally_rebound(ScopeId::global(), name)
}
