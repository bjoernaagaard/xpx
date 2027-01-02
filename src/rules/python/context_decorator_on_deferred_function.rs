use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_python_semantic::{BindingKind, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::is_unconditional_in_scope;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::unique_eager_binding;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/context-decorator-on-deferred-function",
    name: "context-decorator-on-deferred-function",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Context decorators exit before coroutine and generator bodies run on Python 3.13 and 3.14.",
};

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let [decorator] = func.decorator_list.as_slice() else {
        return;
    };
    let Expr::Call(call) = &decorator.expression else {
        return;
    };
    if !call.arguments.is_empty()
        || !call.func.is_name_expr()
        || checker.semantic().current_statement_parent().is_some()
        || !is_context_factory(checker, &call.func)
    {
        return;
    }

    // Only scan disjoint module-level targets, never the (potentially shared) factory body.
    let mut body = FunctionBody::default();
    body.visit_body(&func.body);
    if !body.has_with && func.is_async != body.has_yield {
        checker.report(
            &RULE,
            call.range(),
            "This context decorator exits before the body runs on Python 3.13 and 3.14. Use an explicit `with` inside the function if the context must cover its body.",
        );
    }
}

fn is_context_factory(checker: &Checker<'_>, callee: &Expr) -> bool {
    let sem = checker.semantic();
    let Some(id) = unique_eager_binding(checker, callee, None) else {
        return false;
    };
    let binding = sem.binding(id);
    let BindingKind::FunctionDefinition(scope) = binding.kind else {
        return false;
    };
    let ScopeKind::Function(factory) = sem.scopes[scope].kind else {
        return false;
    };
    let [decorator] = factory.decorator_list.as_slice() else {
        return false;
    };
    !factory.is_async
        && factory.end() <= callee.start()
        && binding.scope.is_global()
        && binding
            .statement(sem)
            .is_some_and(|stmt| is_unconditional_in_scope(checker, binding.scope, stmt))
        && sem.matches_qualified_name(&decorator.expression, &["contextlib", "contextmanager"])
        && super::imported(checker, &decorator.expression, "contextlib")
}

#[derive(Default)]
struct FunctionBody {
    has_yield: bool,
    has_with: bool,
}

impl<'a> Visitor<'a> for FunctionBody {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.has_with {
            return;
        }
        match stmt {
            Stmt::With(_) => self.has_with = true,
            // Defaults, decorators and class bases execute here, unlike nested bodies.
            Stmt::FunctionDef(inner) => {
                for decorator in &inner.decorator_list {
                    self.visit_decorator(decorator);
                }
                self.visit_parameters(&inner.parameters);
            }
            Stmt::ClassDef(inner) => {
                for decorator in &inner.decorator_list {
                    self.visit_decorator(decorator);
                }
                if let Some(args) = &inner.arguments {
                    self.visit_arguments(args);
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.has_yield {
            return;
        }
        match expr {
            Expr::Yield(_) | Expr::YieldFrom(_) => self.has_yield = true,
            Expr::Lambda(lambda) => {
                if let Some(params) = &lambda.parameters {
                    self.visit_parameters(params);
                }
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}
