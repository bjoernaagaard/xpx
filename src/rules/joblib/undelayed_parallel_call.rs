use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{BindingId, BindingKind, ScopeId};
use ruff_text_size::Ranged;

use super::joblib_member;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{in_raises_context, unique_eager_binding};

pub static RULE: RuleMeta = RuleMeta {
    id: "joblib/undelayed-parallel-call",
    name: "undelayed-parallel-call",
    pack: Pack::Joblib,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Delay the function, not its result, when submitting tasks to joblib.Parallel.",
};

const MESSAGE: &str = "Parallel receives an uncalled delayed wrapper, not a task. Use delayed(f)(x) where f is the callable to run (or delayed(factory(cfg))(x) for a callable factory).";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if checker.is_rule_enabled(&RULE) && is_undelayed_parallel_call(checker, call) {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn is_undelayed_parallel_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if call.arguments.len() != 1
        || !call
            .arguments
            .find_argument_value("function", 0)
            .is_some_and(Expr::is_call_expr)
    {
        return false;
    }
    let sem = checker.semantic();
    if sem.in_annotation() || sem.in_type_alias_value() {
        return false;
    }
    let mut ancestors = sem.current_expressions();
    let (Some(delayed_expr), Some(container), Some(Expr::Call(outer_call))) =
        (ancestors.next(), ancestors.next(), ancestors.next())
    else {
        return false;
    };
    let Some(in_comp) = container_contains_element(container, delayed_expr) else {
        return false;
    };
    if outer_call.arguments.len() != 1
        || !outer_call
            .arguments
            .find_argument_value("iterable", 0)
            .is_some_and(|arg| std::ptr::eq(arg, container))
    {
        return false;
    }
    if !joblib_member(checker, &call.func, "delayed") {
        return false;
    }
    let outer_scope = if in_comp {
        sem.current_scope_ids()
            .nth(1)
            .unwrap_or_else(ScopeId::global)
    } else {
        sem.scope_id
    };
    checker.with_eval_scope(outer_scope, || {
        is_parallel_callable(checker, &outer_call.func)
    }) && !in_raises_context(checker)
}

fn container_contains_element(container: &Expr, elem: &Expr) -> Option<bool> {
    match container {
        Expr::Generator(gen_expr) => std::ptr::eq(gen_expr.elt.as_ref(), elem).then_some(true),
        Expr::ListComp(comp) => std::ptr::eq(comp.elt.as_ref(), elem).then_some(true),
        Expr::List(_) | Expr::Tuple(_) => Some(false),
        _ => None,
    }
}

fn is_parallel_callable(checker: &Checker<'_>, func: &Expr) -> bool {
    let target = match func {
        Expr::Attribute(attr) if attr.attr.as_str() == "__call__" => attr.value.as_ref(),
        other => other,
    };
    if !target.is_name_expr() {
        return is_parallel_ctor(checker, target);
    }
    let Some(id) = unique_eager_binding(checker, target, None) else {
        return false;
    };
    match checker.semantic().binding(id).kind {
        BindingKind::Assignment => {
            checker.all_assignments_match(target, |rhs| is_parallel_ctor(checker, rhs))
        }
        BindingKind::WithItemVar => is_parallel_with_binding(checker, id),
        _ => false,
    }
}

fn is_parallel_ctor(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(ctor) = expr else {
        return false;
    };
    if joblib_member(checker, &ctor.func, "Parallel") {
        return true;
    }
    ctor.func.is_name_expr()
        && unique_eager_binding(checker, &ctor.func, None).is_some()
        && checker.all_assignments_match(&ctor.func, |rhs| joblib_member(checker, rhs, "Parallel"))
}

fn is_parallel_with_binding(checker: &Checker<'_>, id: BindingId) -> bool {
    let sem = checker.semantic();
    let binding = sem.binding(id);
    let Some(Stmt::With(with_stmt)) = binding.statement(sem) else {
        return false;
    };
    !with_stmt.is_async
        && with_stmt.items.iter().any(|item| {
            matches!(
                item.optional_vars.as_deref(),
                Some(Expr::Name(var)) if var.range() == binding.range()
            ) && checker.with_eval_scope(binding.scope, || {
                is_parallel_ctor(checker, &item.context_expr)
            })
        })
}
