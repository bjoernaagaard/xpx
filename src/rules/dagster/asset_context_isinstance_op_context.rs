use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::{BindingKind, Scope, ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, is_unshadowed_builtin, unique_eager_binding};

use super::is_import;

pub static RULE: RuleMeta = RuleMeta {
    id: "dagster/asset-context-isinstance-op-context",
    name: "asset-context-isinstance-op-context",
    pack: Pack::Dagster,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Avoid checking isinstance(..., OpExecutionContext) on AssetExecutionContext.",
};

const ASSET_CTX: &str = "AssetExecutionContext";
const FACTORY_MSG: &str = "isinstance(..., OpExecutionContext) is always False for AssetExecutionContext since Dagster 1.9; check (OpExecutionContext, AssetExecutionContext) or remove the dead branch.";
const ANNOTATION_MSG: &str = "AssetExecutionContext is no longer a subclass of OpExecutionContext since Dagster 1.9, so isinstance(..., OpExecutionContext) is False for AssetExecutionContext values; check whether direct callers also pass OpExecutionContext before changing this branch, or check (OpExecutionContext, AssetExecutionContext).";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let ([obj, classinfo], []) = (&*call.arguments.args, &*call.arguments.keywords) else {
        return;
    };
    let sem = checker.semantic();
    if obj.is_name_expr()
        && !classinfo.is_starred_expr()
        && !sem.in_annotation()
        && !sem.in_type_alias_value()
        && is_builtin_isinstance(checker, &call.func)
        && is_import(checker, classinfo, &["dagster", "OpExecutionContext"])
        && let Some(message) = asset_context_message(checker, obj)
        && !has_dual_context_subclass(checker)
    {
        checker.report(&RULE, call.range(), message);
    }
}

fn is_builtin_isinstance(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    sem.resolve_builtin_symbol(func) == Some("isinstance")
        && !sem.current_scopes().any(Scope::uses_star_imports)
        && ((sem.matches_qualified_name(func, &["", "isinstance"])
            && is_unshadowed_builtin(checker, "isinstance")
            && !ambiguous_class_binding(checker, func))
            || is_import(checker, func, &["builtins", "isinstance"]))
}

fn asset_context_message(checker: &Checker<'_>, obj: &Expr) -> Option<&'static str> {
    let id = unique_eager_binding(checker, obj, None)?;
    let sem = checker.semantic();
    let binding = sem.binding(id);
    match binding.kind {
        BindingKind::Argument => {
            let ScopeKind::Function(func) = sem.scopes[binding.scope].kind else {
                return None;
            };
            let def_scope = sem.scopes.ancestor_ids(binding.scope).nth(1);
            func.parameters
                .iter_non_variadic_params()
                .find(|p| p.name().range() == binding.range())
                .and_then(|p| p.annotation())
                .is_some_and(|ann| {
                    is_asset_context_annotation(
                        checker,
                        def_scope.unwrap_or_else(ScopeId::global),
                        ann,
                    )
                })
                .then_some(ANNOTATION_MSG)
        }
        BindingKind::Assignment => checker
            .all_assignments_match(obj, |rhs| {
                let Expr::Call(call) = rhs else { return false };
                is_import(checker, &call.func, &["dagster", "build_asset_context"])
                    || (call.arguments.is_empty()
                        && is_import(checker, &call.func, &["dagster", ASSET_CTX, "get"]))
            })
            .then_some(FACTORY_MSG),
        _ => None,
    }
}

fn is_asset_context_annotation(checker: &Checker<'_>, def_scope: ScopeId, ann: &Expr) -> bool {
    let (sem, Some(head)) = (checker.semantic(), expr_head_name(ann)) else {
        return false;
    };
    if sem.resolve_name(head).is_some() {
        return checker.with_eval_scope(def_scope, || {
            is_import(checker, ann, &["dagster", ASSET_CTX])
        });
    }
    sem.future_annotations_or_stub()
        && sem
            .lookup_symbol_in_scope(&head.id, def_scope, false)
            .binding_id()
            .is_some_and(|bid| {
                let scope = sem.binding(bid).scope;
                scope == ScopeId::global()
                    && !has_class_scope_name_collision(sem, &head.id)
                    && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
            })
        && checker.resolve_deferred_member_in_modules(ann, &["dagster"], ASSET_CTX, true)
            == Some(true)
}

fn has_dual_context_subclass(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    sem.scopes.iter_enumerated().any(|(id, scope)| {
        let ScopeKind::Class(cls) = scope.kind else {
            return false;
        };
        let bases = cls.bases();
        let parent = sem.scopes.ancestor_ids(id).nth(1);
        bases.len() >= 2
            && checker.with_eval_scope(parent.unwrap_or_else(ScopeId::global), || {
                let direct = |expr: &Expr, name| {
                    sem.matches_qualified_name(expr, &["dagster", name])
                        && checker.resolves_unambiguously_to_module(expr, "dagster")
                };
                let has = |name| {
                    bases.iter().any(|b| {
                        direct(b, name) || checker.all_assignments_match(b, |rhs| direct(rhs, name))
                    })
                };
                has(ASSET_CTX) && has("OpExecutionContext")
            })
    })
}
