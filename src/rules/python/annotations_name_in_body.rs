use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{ExceptHandler, Expr, ExprAttribute, ExprCall, ExprContext, ExprName, Stmt};
use ruff_python_semantic::{BindingKind, Scope, ScopeKind};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/annotations-name-in-body",
    name: "annotations-name-in-body",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Do not read __annotations__ directly while a class or module body runs.",
};

const MESSAGE: &str = "Python 3.14 does not create __annotations__ while a class or module body runs. List the names explicitly, or read ClassName.__annotations__ after the class statement.";

pub fn check_name(checker: &mut Checker<'_>, name: &ExprName) {
    if !matches!(name.ctx, ExprContext::Load)
        || checker.is_shadowed_by_active_type_param("__annotations__", None)
    {
        return;
    }
    check_body_read(checker, name.range());
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let Expr::Call(recv_call) = attr.value.as_ref() else {
        return;
    };
    if !recv_call.arguments.is_empty() || !call.arguments.keywords.is_empty() {
        return;
    }
    let key = match call.arguments.args.as_ref() {
        [key] => key,
        [key, default] if !default.is_starred_expr() => key,
        _ => return,
    };
    if !matches!(key, Expr::StringLiteral(s) if s.value.to_str() == "__annotations__") {
        return;
    }
    let allowed: &[&str] = match checker.semantic().current_scope().kind {
        ScopeKind::Module => &["locals", "vars", "globals"],
        ScopeKind::Class(_) => &["locals", "vars"],
        _ => return,
    };
    if !super::is_builtin_any(checker, &recv_call.func, allowed) {
        return;
    }
    check_body_read(checker, call.range());
}

fn check_body_read(checker: &mut Checker<'_>, range: TextRange) {
    let sem = checker.semantic();
    if sem.future_annotations_or_stub() || sem.in_deferred_type_alias_value() {
        return;
    }
    let scope = sem.current_scope();
    let body = match scope.kind {
        ScopeKind::Module => checker.module_body(),
        ScopeKind::Class(cls) => &cls.body,
        _ => return,
    };
    if scope_binds_annotations_before(checker, scope, range.start())
        || in_version_info_guard(checker, range)
        || !body_has_annotated_name(body)
    {
        return;
    }
    checker.report(&RULE, range, MESSAGE);
}

fn scope_binds_annotations_before(
    checker: &Checker<'_>,
    scope: &Scope<'_>,
    read_start: TextSize,
) -> bool {
    let sem = checker.semantic();
    scope.get_all("__annotations__").any(|bid| {
        let binding = sem.binding(bid);
        match binding.kind {
            BindingKind::Annotation
            | BindingKind::Deletion
            | BindingKind::Global(_)
            | BindingKind::Nonlocal(_, _)
            | BindingKind::Builtin
            | BindingKind::FutureImport
            | BindingKind::Export(_)
            | BindingKind::UnboundException(_) => false,
            BindingKind::NamedExprAssignment => binding
                .source
                .and_then(|id| sem.expression(id))
                .is_some_and(|expr| expr.end() <= read_start),
            BindingKind::LoopVar => binding.statement(sem).is_some_and(|stmt| match stmt {
                Stmt::For(for_stmt) => for_stmt.iter.end() <= read_start,
                _ => binding.end() <= read_start,
            }),
            BindingKind::WithItemVar => binding.end() <= read_start,
            BindingKind::BoundException => binding.statement(sem).is_some_and(|stmt| {
                stmt.range().contains(read_start) && binding.end() <= read_start
            }),
            _ => binding.statement(sem).is_some_and(|stmt| match stmt {
                Stmt::AugAssign(_) => false,
                Stmt::Match(_) => binding.end() <= read_start,
                _ => stmt.end() <= read_start,
            }),
        }
    })
}

fn body_has_annotated_name(body: &[Stmt]) -> bool {
    body.iter().any(stmt_has_annotated_name)
}

fn stmt_has_annotated_name(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::AnnAssign(ann) => ann.simple && ann.target.is_name_expr(),
        Stmt::If(if_stmt) => {
            body_has_annotated_name(&if_stmt.body)
                || if_stmt
                    .elif_else_clauses
                    .iter()
                    .any(|clause| body_has_annotated_name(&clause.body))
        }
        Stmt::For(for_stmt) => {
            body_has_annotated_name(&for_stmt.body) || body_has_annotated_name(&for_stmt.orelse)
        }
        Stmt::While(while_stmt) => {
            body_has_annotated_name(&while_stmt.body) || body_has_annotated_name(&while_stmt.orelse)
        }
        Stmt::With(with_stmt) => body_has_annotated_name(&with_stmt.body),
        Stmt::Try(try_stmt) => {
            body_has_annotated_name(&try_stmt.body)
                || try_stmt.handlers.iter().any(|handler| {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    body_has_annotated_name(&h.body)
                })
                || body_has_annotated_name(&try_stmt.orelse)
                || body_has_annotated_name(&try_stmt.finalbody)
        }
        Stmt::Match(match_stmt) => match_stmt
            .cases
            .iter()
            .any(|case| body_has_annotated_name(&case.body)),
        _ => false,
    }
}

fn in_version_info_guard(checker: &Checker<'_>, range: TextRange) -> bool {
    let sem = checker.semantic();
    if sem.current_expressions().any(|expr| match expr {
        Expr::If(branch) => {
            !branch.test.range().contains_range(range)
                && expr_tests_version_info(checker, &branch.test)
        }
        Expr::BoolOp(bool_op) => bool_op
            .values
            .iter()
            .take_while(|val| !val.range().contains_range(range))
            .any(|val| expr_tests_version_info(checker, val)),
        _ => false,
    }) {
        return true;
    }
    sem.current_statements()
        .any(|stmt| stmt_guards_with_version_info(checker, stmt, range))
}

fn stmt_guards_with_version_info(checker: &Checker<'_>, stmt: &Stmt, range: TextRange) -> bool {
    match stmt {
        Stmt::If(if_stmt) => {
            if if_stmt.test.range().contains_range(range) {
                return false;
            }
            checker.with_eval_scope(checker.guard_scope(stmt), || {
                if expr_tests_version_info(checker, &if_stmt.test) {
                    return true;
                }
                if if_stmt.body.iter().any(|s| s.range().contains_range(range)) {
                    return false;
                }
                for clause in &if_stmt.elif_else_clauses {
                    if let Some(test) = &clause.test {
                        if test.range().contains_range(range) {
                            return false;
                        }
                        if expr_tests_version_info(checker, test) {
                            return true;
                        }
                    }
                    if clause.body.iter().any(|s| s.range().contains_range(range)) {
                        return false;
                    }
                }
                false
            })
        }
        Stmt::While(while_stmt) => {
            !while_stmt.test.range().contains_range(range)
                && checker.with_eval_scope(checker.guard_scope(stmt), || {
                    expr_tests_version_info(checker, &while_stmt.test)
                })
        }
        Stmt::Match(match_stmt) => {
            if match_stmt.subject.range().contains_range(range) {
                return false;
            }
            checker.with_eval_scope(checker.guard_scope(stmt), || {
                if expr_tests_version_info(checker, &match_stmt.subject) {
                    return true;
                }
                match_stmt.cases.iter().any(|case| {
                    case.body.iter().any(|s| s.range().contains_range(range))
                        && case
                            .guard
                            .as_deref()
                            .is_some_and(|guard| expr_tests_version_info(checker, guard))
                })
            })
        }
        _ => false,
    }
}

fn expr_tests_version_info(checker: &Checker<'_>, expr: &Expr) -> bool {
    any_over_expr(expr, |sub| {
        is_version_info_expr(checker, sub)
            || (sub.is_name_expr()
                && checker.all_assignments_match(sub, |rhs| {
                    any_over_expr(rhs, |inner| is_version_info_expr(checker, inner))
                }))
    })
}

fn is_version_info_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(expr, Expr::Attribute(_) | Expr::Name(_))
        && checker
            .semantic()
            .matches_qualified_name(expr, &["sys", "version_info"])
}
