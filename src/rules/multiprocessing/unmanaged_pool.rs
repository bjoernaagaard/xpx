use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{BindingId, NodeId, Scope, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{builtin_argument, is_name, is_unshadowed_builtin};

use super::{
    assigned_call, has_member_override, in_main_guard, is_pool, sole_local, unambiguous_head,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "multiprocessing/unmanaged-pool",
    name: "unmanaged-pool",
    pack: Pack::Multiprocessing,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Close process pools after the work completes.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt, call: &ExprCall, pool: BindingId) {
    if !owns_pool(checker, stmt)
        || checker
            .semantic()
            .current_scopes()
            .any(Scope::uses_star_imports)
        || !is_pool(checker, &call.func)
        || has_member_override(checker, &call.func, "Pool")
        || !unmanaged(checker, pool)
    {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        "This process pool has no explicit shutdown. Use a pool context for completed work, or close and join after submitting asynchronous work.",
    );
}

fn owns_pool(checker: &Checker<'_>, stmt: &Stmt) -> bool {
    let sem = checker.semantic();
    match sem.current_scope().kind {
        ScopeKind::Function(_) => true,
        // A module with an explicit export list can publish names via strings.
        ScopeKind::Module
            if !sem.global_scope().has("__all__") && is_unshadowed_builtin(checker, "__name__") =>
        {
            sem.current_statements()
                .any(|parent| in_main_guard(stmt, parent))
        }
        _ => false,
    }
}

// Require every read to be a known operation on this pool. A bare name (including
// `with pool`), a captured method, cleanup, or a reference in another scope vetoes it.
fn unmanaged(checker: &Checker<'_>, pool: BindingId) -> bool {
    let sem = checker.semantic();
    let mut submitted = false;
    for id in sem.binding(pool).references() {
        let reference = sem.reference(id);
        let Some(node) = reference.expression_id() else {
            return false;
        };
        let mut parents = sem.expressions(node).skip(1);
        let (Some(Expr::Attribute(method)), Some(Expr::Call(call))) =
            (parents.next(), parents.next())
        else {
            return false;
        };
        if reference.scope_id() != sem.scope_id || call.func.range() != method.range() {
            return false;
        }
        match method.attr.as_str() {
            "join" => continue,
            "map" | "starmap" | "apply" => (),
            "imap" | "imap_unordered" | "map_async" | "starmap_async" | "apply_async" => {
                if !result_stays_local(checker, node, call, parents.next(), parents.next()) {
                    return false;
                }
            }
            _ => return false,
        }
        submitted = true;
    }
    submitted
}

// Follow at most one assignment of an iterator or async handle. Never assume a
// caller receiving one has finished using the pool.
fn result_stays_local(
    checker: &Checker<'_>,
    node: NodeId,
    call: &ExprCall,
    parent: Option<&Expr>,
    grandparent: Option<&Expr>,
) -> bool {
    let sem = checker.semantic();
    if let Some(parent) = parent {
        return consumed(checker, parent, grandparent);
    }
    let stmt = sem.statement(node);
    match stmt {
        Stmt::Expr(_) => return true,
        Stmt::For(loop_) => return loop_.iter.range() == call.range(),
        _ => (),
    }
    let Some((target, value)) = assigned_call(stmt) else {
        return false;
    };
    let Some(result) = sole_local(checker, target) else {
        return false;
    };
    value.range() == call.range() && sem.binding(result).references().all(|id| {
        let reference = sem.reference(id);
        let Some(node) = reference.expression_id() else {
            return false;
        };
        if reference.scope_id() != sem.scope_id {
            return false;
        }
        let mut parents = sem.expressions(node).skip(1);
        match parents.next() {
            Some(parent) => consumed(checker, parent, parents.next()),
            None => {
                matches!(sem.statement(node), Stmt::For(f) if f.iter.range() == reference.range())
            }
        }
    })
}

fn consumed(checker: &Checker<'_>, parent: &Expr, grandparent: Option<&Expr>) -> bool {
    match parent {
        // Only the first iterable runs in the owner's scope. Generator expressions
        // also evaluate that iterable here, but can leave it pending on return.
        Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) => true,
        Expr::Attribute(attr) => {
            matches!(
                attr.attr.as_str(),
                "get" | "wait" | "ready" | "successful" | "next"
            ) && matches!(grandparent, Some(Expr::Call(call)) if call.func.range() == attr.range())
        }
        Expr::Call(call) => {
            let Some(name) = checker.semantic().resolve_builtin_symbol(&call.func) else {
                return false;
            };
            matches!(
                name,
                "list"
                    | "tuple"
                    | "set"
                    | "frozenset"
                    | "dict"
                    | "sorted"
                    | "sum"
                    | "min"
                    | "max"
                    | "all"
                    | "any"
                    | "next"
            ) && builtin_argument(checker, parent, name).is_some()
                && ((is_name(&call.func, name) && is_unshadowed_builtin(checker, name))
                    || (unambiguous_head(checker, &call.func)
                        && checker.resolves_unambiguously_to_module(&call.func, "builtins")))
        }
        _ => false,
    }
}
