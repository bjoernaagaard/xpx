use ruff_python_ast::{
    ExceptHandler, Expr, Stmt, StmtTry,
    helpers::{any_over_body, any_over_expr},
    token::TokenKind,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/fallback-on-exception",
    name: "fallback-on-exception",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Surface failures hidden by a broad exception and a fallback call.",
};

const MESSAGE: &str = "Catching a broad exception without logging or re-raising and calling a fallback implementation hides failures behind a legacy code path. Fix or fail loudly on the primary path.";

pub fn check(checker: &mut Checker<'_>, stmt: &StmtTry) {
    if stmt.is_star
        || !stmt
            .handlers
            .iter()
            .any(|handler| silent_fallback(checker, handler))
        || stmt
            .body
            .iter()
            .any(|s| matches!(s, Stmt::Import(_) | Stmt::ImportFrom(_)))
        || !any_over_body(&stmt.body, Expr::is_call_expr)
    {
        return;
    }
    checker.report(&RULE, stmt.range(), MESSAGE);
}

fn silent_fallback(checker: &Checker<'_>, handler: &ExceptHandler) -> bool {
    let ExceptHandler::ExceptHandler(handler) = handler;
    handler.name.is_none()
        && handler.type_.as_deref().is_none_or(broad)
        && handler.body.iter().any(|s| {
            let value = match s {
                Stmt::Return(r) => r.value.as_deref(),
                Stmt::Assign(a) => Some(a.value.as_ref()),
                Stmt::AnnAssign(a) => a.value.as_deref(),
                _ => None,
            };
            value.is_some_and(|e| any_over_expr(e, Expr::is_call_expr))
        })
        && !checker
            .tokens()
            .in_range(handler.range())
            .iter()
            .any(|t| t.kind() == TokenKind::Raise)
        && !any_over_body(&handler.body, logs)
}

fn broad(expr: &Expr) -> bool {
    match expr {
        Expr::Name(n) => matches!(n.id.as_str(), "Exception" | "BaseException"),
        Expr::Attribute(a) => matches!(a.attr.as_str(), "Exception" | "BaseException"),
        Expr::Tuple(t) => t.elts.iter().any(broad),
        _ => false,
    }
}

fn logs(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    let mut root = attr.value.as_ref();
    while let Expr::Attribute(a) = root {
        root = &a.value;
    }
    matches!(root,Expr::Name(n) if matches!(n.id.as_str(),"log"|"logger"|"logging"))
}
