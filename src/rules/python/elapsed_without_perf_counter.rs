use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprBinOp, ExprName, Stmt};
use ruff_python_semantic::BindingKind;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::{Checker, expr_head_name};
use crate::edits::{has_class_scope_name_collision, is_unconditional_in_scope};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/elapsed-without-perf-counter",
    name: "elapsed-without-perf-counter",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Measure durations with time.perf_counter at both endpoints.",
};

const MESSAGE: &str = "This measures a duration with the clock of the system, which can be set back. Read time.perf_counter() in both places, which only moves forward.";
const SAVED_MESSAGE: &str = "This measures a duration with the clock of the system, which can be set back. For elapsed time, use the time module's perf_counter() at both endpoints. Keep wall-clock readings for timestamps.";

pub fn check(checker: &mut Checker<'_>, sub: &ExprBinOp) {
    let Expr::Name(start_name) = sub.right.as_ref() else {
        return;
    };
    match sub.left.as_ref() {
        Expr::Call(_) => {
            if let Some(end) = clock(checker, &sub.left) {
                check_direct(checker, sub, start_name, end);
            }
        }
        Expr::Name(end_name) => check_saved(checker, sub, start_name, end_name),
        _ => {}
    }
}

fn check_direct(checker: &mut Checker<'_>, sub: &ExprBinOp, name: &ExprName, end: TextRange) {
    let sem = checker.semantic();
    let Some(id) = sem.resolve_name(name) else {
        return;
    };
    let binding = sem.binding(id);
    if binding.scope != sem.scope_id {
        return;
    }
    let Some(Stmt::Assign(assign)) = binding.statement(sem) else {
        return;
    };
    if !matches!(assign.targets.as_slice(), [Expr::Name(n)] if n.id == name.id) {
        return;
    }
    let Some(start) = clock(checker, &assign.value) else {
        return;
    };
    let fix = if binding.references().count() == 1
        && sem.scopes[binding.scope].get_all(name.id.as_str()).count() == 1
        && sem.rebinding_scopes(id).is_none()
        && start.start() < end.start()
    {
        endpoint(checker, &assign.value)
            .zip(endpoint(checker, &sub.left))
            .map(|(a, b)| Fix::unsafe_edits(a, [b]))
    } else {
        None
    };
    checker.report_full(&RULE, RULE.severity, sub.range(), MESSAGE, fix);
}

fn check_saved(
    checker: &mut Checker<'_>,
    sub: &ExprBinOp,
    start_name: &ExprName,
    end_name: &ExprName,
) {
    let sem = checker.semantic();
    if start_name.id == end_name.id || sem.in_annotation() || sem.in_type_alias_value() {
        return;
    }
    let (Some(start_stmt), Some(end_stmt)) = (
        saved_clock_stmt(checker, &sub.right, start_name),
        saved_clock_stmt(checker, &sub.left, end_name),
    ) else {
        return;
    };
    if start_stmt.end() <= end_stmt.start() && end_stmt.end() <= sub.start() {
        checker.report(&RULE, sub.range(), SAVED_MESSAGE);
    }
}

fn saved_clock_stmt(checker: &Checker<'_>, expr: &Expr, name: &ExprName) -> Option<TextRange> {
    let sem = checker.semantic();
    let id = sem.resolve_name(name)?;
    let binding = sem.binding(id);
    if binding.scope != sem.scope_id
        || !matches!(binding.kind, BindingKind::Assignment)
        || sem.rebinding_scopes(id).is_some()
        || checker.externally_rebound(binding.scope, name.id.as_str())
        || has_class_scope_name_collision(sem, name.id.as_str())
    {
        return None;
    }
    let mut bindings = sem.scopes[binding.scope].get_all(name.id.as_str());
    if !matches!((bindings.next(), bindings.next()), (Some(only), None) if only == id) {
        return None;
    }
    if crate::rules::ambiguous_class_binding(checker, expr) {
        return None;
    }
    let stmt = binding.statement(sem)?;
    let (target, rhs) = super::assignment(stmt)?;
    if target != name.id.as_str() || matches!(stmt, Stmt::AnnAssign(ann) if !ann.simple) {
        return None;
    }
    is_unambiguous_time_call(checker, rhs).then_some(stmt.range())
}

fn is_unambiguous_time_call(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Some(call) = expr.as_call_expr() else {
        return false;
    };
    if !call.arguments.is_empty() {
        return false;
    }
    let Some((head, scope)) =
        expr_head_name(&call.func).zip(checker.eager_head_binding_scope(&call.func))
    else {
        return false;
    };
    let sem = checker.semantic();
    let mut bindings = sem.scopes[scope].get_all(&head.id);
    let (Some(import_id), None) = (bindings.next(), bindings.next()) else {
        return false;
    };
    if has_class_scope_name_collision(sem, &head.id)
        || !sem.matches_qualified_name(&call.func, &["time", "time"])
        || !checker.resolves_unambiguously_to_module(&call.func, "time")
        || checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        || crate::rules::ambiguous_class_binding(checker, &call.func)
    {
        return false;
    }
    let Some(stmt) = sem.binding(import_id).statement(sem) else {
        return false;
    };
    if scope.is_global() && !is_unconditional_in_scope(checker, scope, stmt) {
        return false;
    }
    scope != sem.scope_id || stmt.end() <= call.start()
}

fn clock(checker: &Checker<'_>, expr: &Expr) -> Option<TextRange> {
    let call = expr.as_call_expr()?;
    let attr = call.func.as_attribute_expr()?;
    if !call.arguments.is_empty()
        || attr.attr.as_str() != "time"
        || !checker
            .semantic()
            .matches_qualified_name(&call.func, &["time", "time"])
    {
        return None;
    }
    (attr.value.as_name_expr()?.id == "time"
        || checker.resolves_unambiguously_to_module(&call.func, "time"))
    .then_some(attr.attr.range())
}

fn endpoint(checker: &Checker<'_>, expr: &Expr) -> Option<Edit> {
    let attr = expr.as_call_expr()?.func.as_attribute_expr()?;
    checker
        .resolves_unambiguously_to_module(&attr.value, "time")
        .then(|| Edit::range_replacement("perf_counter".to_owned(), attr.attr.range()))
}
