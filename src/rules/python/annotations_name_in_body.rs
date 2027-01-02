use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprContext, ExprName, Stmt};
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
        || super::version_guarded(checker, range, super::VersionGuard::Any)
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
    struct Finder(bool);
    impl<'a> StatementVisitor<'a> for Finder {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.0 {
                return;
            }
            match stmt {
                Stmt::AnnAssign(ann) if ann.simple && ann.target.is_name_expr() => self.0 = true,
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut finder = Finder(false);
    finder.visit_body(body);
    finder.0
}
