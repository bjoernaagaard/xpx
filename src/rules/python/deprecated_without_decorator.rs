use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/deprecated-without-decorator",
    name: "deprecated-without-decorator",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Mark deprecated functions with a decorator.",
};

const MESSAGE: &str = "This function warns that it is deprecated only when it runs. Mark it with @deprecated from warnings or typing_extensions, so the type checker reports every call to it.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    let Stmt::Expr(stmt) = sem.current_statement() else {
        return;
    };
    let Some(Stmt::FunctionDef(func)) = sem.current_statement_parent() else {
        return;
    };
    if stmt.value.range() != call.range()
        || func.name.as_str() == "__getattr__"
        || !sem.matches_qualified_name(&call.func, &["warnings", "warn"])
    {
        return;
    }
    // Skip functions already decorated with @deprecated.
    if func
        .decorator_list
        .iter()
        .any(|d| crate::rules::is_deprecated_decorator(checker, d))
    {
        return;
    }
    // Skip warning helpers with stacklevel >= 3.
    if call
        .arguments
        .find_argument_value("stacklevel", 2)
        .and_then(crate::rules::int_value)
        .is_some_and(|level| level >= 3)
    {
        return;
    }
    // Require a literal message (skip dynamic warning helper functions).
    let Some(msg_arg) = call.arguments.find_argument_value("message", 0) else {
        return;
    };
    if !msg_arg.is_string_literal_expr() {
        return;
    }
    // Check only the actual category parameter (positional slot 1 or keyword `category=`),
    // never unrelated arguments like `source=DeprecationWarning`.
    let Some(category) = call.arguments.find_argument_value("category", 1) else {
        return;
    };
    let is_deprecation_cat = sem.match_builtin_expr(category, "DeprecationWarning")
        || sem.match_builtin_expr(category, "PendingDeprecationWarning");
    if !is_deprecation_cat {
        return;
    }
    // Skip warnings that only fire after an early return, yield, or raise.
    for prior in &func.body {
        if prior.range() == stmt.range() {
            break;
        }
        if contains_early_exit(prior) {
            return;
        }
    }
    let unambiguous = checker.resolves_unambiguously_to_module(&call.func, "warnings");
    if !unambiguous && !matches!(checker.slice(call.func.as_ref()), "warn" | "warnings.warn") {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}

fn contains_early_exit(stmt: &Stmt) -> bool {
    ruff_python_ast::helpers::any_over_stmt(stmt, |expr| {
        matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_))
    }) || has_return_or_raise(stmt)
}

fn has_return_or_raise(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return(_) | Stmt::Raise(_) => true,
        Stmt::If(s) => {
            s.body.iter().any(has_return_or_raise)
                || s.elif_else_clauses
                    .iter()
                    .any(|c| c.body.iter().any(has_return_or_raise))
        }
        Stmt::For(s) => {
            s.body.iter().any(has_return_or_raise) || s.orelse.iter().any(has_return_or_raise)
        }
        Stmt::While(s) => {
            s.body.iter().any(has_return_or_raise) || s.orelse.iter().any(has_return_or_raise)
        }
        Stmt::With(s) => s.body.iter().any(has_return_or_raise),
        Stmt::Try(s) => {
            s.body.iter().any(has_return_or_raise)
                || s.handlers.iter().any(|h| {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(eh) = h;
                    eh.body.iter().any(has_return_or_raise)
                })
                || s.orelse.iter().any(has_return_or_raise)
                || s.finalbody.iter().any(has_return_or_raise)
        }
        Stmt::Match(s) => s
            .cases
            .iter()
            .any(|c| c.body.iter().any(has_return_or_raise)),
        _ => false,
    }
}
