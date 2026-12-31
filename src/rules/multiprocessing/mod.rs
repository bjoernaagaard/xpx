pub mod join_before_queue_get;
pub mod pool_without_main_guard;
pub mod unmanaged_pool;
pub mod unused_pool;

pub(crate) use pool_without_main_guard::ModuleCache;

use ruff_python_ast::{CmpOp, Expr, ExprCall, ExprName, Stmt};
use ruff_python_semantic::BindingId;
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::is_name;

pub const RULES: &[&RuleMeta] = &[
    &join_before_queue_get::RULE,
    &pool_without_main_guard::RULE,
    &unmanaged_pool::RULE,
    &unused_pool::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    let Some((target, call)) = assigned_call(stmt) else {
        return;
    };
    let Some(binding) = sole_local(checker, target) else {
        return;
    };
    if checker.semantic().binding(binding).is_unused() {
        if checker.is_rule_enabled(&unused_pool::RULE) {
            unused_pool::check(checker, stmt, call);
        }
        return;
    }
    if checker.is_rule_enabled(&join_before_queue_get::RULE) {
        join_before_queue_get::check(checker, call, binding);
    }
    if checker.is_rule_enabled(&unmanaged_pool::RULE) {
        unmanaged_pool::check(checker, stmt, call, binding);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&pool_without_main_guard::RULE) {
        pool_without_main_guard::check(checker, call);
    }
}

fn assigned_call(stmt: &Stmt) -> Option<(&ExprName, &ExprCall)> {
    let (target, value) = match stmt {
        Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], a.value.as_ref()),
        Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
        _ => return None,
    };
    Some((target.as_name_expr()?, value.as_call_expr()?))
}

fn sole_local(checker: &Checker<'_>, target: &ExprName) -> Option<BindingId> {
    let sem = checker.semantic();
    let scope = sem.current_scope();
    let name = target.id.as_str();
    let id = scope.get(name)?;
    (sem.binding(id).range() == target.range()
        && scope.shadowed_binding(id).is_none()
        && !checker.externally_rebound(sem.scope_id, name)
        && !has_class_scope_name_collision(sem, name))
    .then_some(id)
}

fn in_main_guard(stmt: &Stmt, parent: &Stmt) -> bool {
    let Stmt::If(branch) = parent else {
        return false;
    };
    let Some((left, CmpOp::Eq, right)) = branch.test.as_compare_expr().and_then(|c| c.as_single())
    else {
        return false;
    };
    // The else suite is not guarded startup.
    branch
        .body
        .last()
        .is_some_and(|last| stmt.end() <= last.end())
        && matches!(
            (left, right),
            (name, Expr::StringLiteral(s)) | (Expr::StringLiteral(s), name)
                if is_name(name, "__name__") && s.value.to_str() == "__main__"
        )
}

fn unambiguous_head(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    let Some(head) = expr_head_name(expr) else {
        return false;
    };
    let Some(id) = sem.only_binding(head) else {
        return false;
    };
    let scope = sem.binding(id).scope;
    // A later local declaration can shadow an earlier load resolved to an outer import.
    sem.scopes[scope].get(&head.id) == Some(id)
        && checker.eager_head_binding_scope(expr) == Some(scope)
        && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        && !has_class_scope_name_collision(sem, &head.id)
}

fn multiprocessing_member(checker: &Checker<'_>, func: &Expr, member: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(func, &["multiprocessing", member])
        && unambiguous_head(checker, func)
        && checker.resolves_unambiguously_to_module(func, "multiprocessing")
}

fn is_context(checker: &Checker<'_>, expr: &Expr) -> bool {
    let created = |value: &Expr| {
        matches!(value, Expr::Call(c)
            if multiprocessing_member(checker, &c.func, "get_context")
                && !has_member_override(checker, &c.func, "get_context"))
    };
    match expr {
        Expr::Call(_) => created(expr),
        Expr::Name(_) => {
            unambiguous_head(checker, expr) && checker.all_assignments_match(expr, created)
        }
        _ => false,
    }
}

fn is_pool(checker: &Checker<'_>, func: &Expr) -> bool {
    match func {
        Expr::Name(_) => multiprocessing_member(checker, func, "Pool"),
        Expr::Attribute(attr) if attr.attr.as_str() == "Pool" => {
            multiprocessing_member(checker, func, "Pool") || is_context(checker, &attr.value)
        }
        _ => false,
    }
}

// Bound the work per constructor even when many assignments share a receiver.
const MAX_RECEIVER_REFERENCES: usize = 128;

// Assigning to mp.Process or ctx.Pool does not rebind the receiver.
fn has_member_override(checker: &Checker<'_>, func: &Expr, member: &str) -> bool {
    let Some(receiver) = func
        .as_attribute_expr()
        .and_then(|a| a.value.as_name_expr())
    else {
        return false;
    };
    let sem = checker.semantic();
    let Some(id) = sem.only_binding(receiver) else {
        return true;
    };
    let binding = sem.binding(id);
    if binding.references.len() > MAX_RECEIVER_REFERENCES {
        return true;
    }
    binding.references().any(|id| {
        let reference = sem.reference(id);
        let Some(node) = reference.expression_id() else {
            return false;
        };
        match sem.expressions(node).nth(1) {
            Some(Expr::Attribute(attr)) => attr.attr.as_str() == member && !attr.ctx.is_load(),
            Some(Expr::Call(call)) => {
                call.arguments.args.first().is_some_and(|arg| arg.range() == reference.range())
                    && matches!(sem.resolve_builtin_symbol(&call.func), Some("setattr" | "delattr"))
                    && !matches!(call.arguments.args.get(1), Some(Expr::StringLiteral(s)) if s.value.to_str() != member)
            }
            _ => false,
        }
    })
}
