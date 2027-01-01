use ruff_python_ast::{BoolOp, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::is_fastapi_app;

pub static RULE: RuleMeta = RuleMeta {
    id: "fastapi/lifespan-overrides-event-handlers",
    name: "lifespan-overrides-event-handlers",
    pack: Pack::Fastapi,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Do not combine lifespan= with on_startup= or on_shutdown= on FastAPI().",
};

const ON_STARTUP_MESSAGE: &str = "FastAPI ignores `on_startup=` when `lifespan=` is also set; move startup and shutdown logic inside the `lifespan` context manager.";
const ON_SHUTDOWN_MESSAGE: &str = "FastAPI ignores `on_shutdown=` when `lifespan=` is also set; move startup and shutdown logic inside the `lifespan` context manager.";
const MAX_NULLABILITY_DEPTH: u8 = 4;

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if call.arguments.keywords.len() < 2 {
        return;
    }
    let Some(lifespan) = call.arguments.find_keyword("lifespan") else {
        return;
    };
    if lifespan.value.is_none_literal_expr() {
        return;
    }
    let has_candidate_handler = call.arguments.keywords.iter().any(|kw| {
        kw.arg
            .as_ref()
            .is_some_and(|arg| matches!(arg.as_str(), "on_startup" | "on_shutdown"))
            && !is_empty_event_handlers_literal(&kw.value)
    });
    if !has_candidate_handler
        || !is_fastapi_app(checker, &call.func)
        || is_none_or_nullable(checker, &lifespan.value, 0)
    {
        return;
    }
    for kw in &call.arguments.keywords {
        let Some(arg) = &kw.arg else {
            continue;
        };
        let message = match arg.as_str() {
            "on_startup" if !is_empty_event_handlers(checker, &kw.value) => ON_STARTUP_MESSAGE,
            "on_shutdown" if !is_empty_event_handlers(checker, &kw.value) => ON_SHUTDOWN_MESSAGE,
            _ => continue,
        };
        checker.report(&RULE, kw.range(), message);
    }
}

fn is_none_or_nullable(checker: &Checker<'_>, expr: &Expr, depth: u8) -> bool {
    if depth >= MAX_NULLABILITY_DEPTH {
        return false;
    }
    match expr {
        Expr::NoneLiteral(_) => true,
        Expr::If(if_expr) => {
            is_none_or_nullable(checker, &if_expr.body, depth + 1)
                || is_none_or_nullable(checker, &if_expr.orelse, depth + 1)
        }
        Expr::BoolOp(bool_op) => match bool_op.op {
            BoolOp::And => bool_op
                .values
                .iter()
                .any(|v| is_none_or_nullable(checker, v, depth + 1)),
            BoolOp::Or => bool_op
                .values
                .last()
                .is_some_and(|v| is_none_or_nullable(checker, v, depth + 1)),
        },
        Expr::Name(_) => {
            checker.all_assignments_match(expr, |rhs| is_none_or_nullable(checker, rhs, depth + 1))
        }
        _ => false,
    }
}

fn is_empty_event_handlers(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_empty_event_handlers_literal(expr)
        || checker.all_assignments_match(expr, is_immutable_empty_event_handlers)
}

fn is_empty_event_handlers_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NoneLiteral(_) => true,
        Expr::List(list) => list.elts.is_empty(),
        Expr::Tuple(tuple) => tuple.elts.is_empty(),
        _ => false,
    }
}

fn is_immutable_empty_event_handlers(expr: &Expr) -> bool {
    match expr {
        Expr::NoneLiteral(_) => true,
        Expr::Tuple(tuple) => tuple.elts.is_empty(),
        _ => false,
    }
}
