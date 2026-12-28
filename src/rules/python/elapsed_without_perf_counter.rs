use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprBinOp, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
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

pub fn check(checker: &mut Checker<'_>, sub: &ExprBinOp) {
    let Expr::Name(name) = sub.right.as_ref() else {
        return;
    };
    let Some(end) = clock(checker, &sub.left) else {
        return;
    };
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
    if !matches!(assign.targets.as_slice(),[Expr::Name(n)] if n.id==name.id) {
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
