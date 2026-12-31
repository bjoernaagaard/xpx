use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, in_raises_context};

pub static RULE: RuleMeta = RuleMeta {
    id: "asyncio/unawaited-gather",
    name: "unawaited-gather",
    pack: Pack::Asyncio,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Do not silently discard a gather future.",
};

const MESSAGE: &str = "This discards the gather future. Await it in async code or save it for later and check the outcome.";
const RETURN_EXCEPTIONS_MESSAGE: &str = "This discards the gather future. Await it in async code or save it for later, and inspect the returned results for exceptions.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    if !checker.is_rule_enabled(&RULE)
        || call.arguments.args.is_empty()
        || sem.current_expression_parent().is_some()
        || !sem.current_statement().is_expr_stmt()
        || !is_asyncio_gather(checker, &call.func)
        || in_raises_context(checker)
    {
        return;
    }

    let message = if returns_exceptions_true(call) {
        RETURN_EXCEPTIONS_MESSAGE
    } else {
        MESSAGE
    };
    checker.report(&RULE, call.range(), message);
}

fn is_asyncio_gather(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    let Some(head) = expr_head_name(func) else {
        return false;
    };
    if has_class_scope_name_collision(sem, &head.id)
        || ambiguous_class_binding(checker, func)
        || !sem.resolve_qualified_name(func).is_some_and(|qn| {
            matches!(
                qn.segments(),
                ["asyncio", "gather"] | ["asyncio", "tasks", "gather"]
            )
        })
    {
        return false;
    }
    let Some((owning_scope, earliest_import_end)) =
        checker.unconditional_module_import_end(func, "asyncio")
    else {
        return false;
    };
    if owning_scope == sem.scope_id && func.start() < earliest_import_end {
        return false;
    }
    !checker.is_shadowed_by_active_type_param(&head.id, Some(owning_scope))
}

fn returns_exceptions_true(call: &ExprCall) -> bool {
    call.arguments
        .find_keyword("return_exceptions")
        .is_some_and(|kw| matches!(&kw.value, Expr::BooleanLiteral(lit) if lit.value))
}
