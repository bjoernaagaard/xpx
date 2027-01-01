use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, has_keyword_unpacking};

pub static RULE: RuleMeta = RuleMeta {
    id: "pytest/wide-scope-instance-fixture",
    name: "wide-scope-instance-fixture",
    pack: Pack::Pytest,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid class, module, package, or session fixture scopes on instance methods.",
};

const MESSAGE: &str = "pytest deprecates this scope on an instance method. Use function scope for instance state, or a class or static method for shared setup.";

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let [decorator] = func.decorator_list.as_slice() else {
        return;
    };
    let Expr::Call(call) = &decorator.expression else {
        return;
    };
    if !call.arguments.args.is_empty() || has_keyword_unpacking(&call.arguments) {
        return;
    }
    let Some(scope_kw) = call.arguments.find_keyword("scope") else {
        return;
    };
    let Some(scope_lit) = scope_kw.value.as_string_literal_expr() else {
        return;
    };
    if !matches!(
        scope_lit.value.to_str(),
        "class" | "module" | "package" | "session"
    ) {
        return;
    }
    if !matches!(
        checker.semantic().current_statement_parent(),
        Some(Stmt::ClassDef(_))
    ) {
        return;
    }
    if !is_pytest_fixture(checker, &call.func) {
        return;
    }
    checker.report(&RULE, scope_kw.value.range(), MESSAGE);
}

fn is_pytest_fixture(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    if !sem.matches_qualified_name(func, &["pytest", "fixture"]) {
        return false;
    }
    let Some(head) = expr_head_name(func) else {
        return false;
    };
    let Some(bid) = sem.resolve_name(head) else {
        return false;
    };
    let scope = sem.binding(bid).scope;
    !has_class_scope_name_collision(sem, &head.id)
        && !ambiguous_class_binding(checker, func)
        && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        && sem
            .lookup_symbol(&head.id)
            .binding_id()
            .is_some_and(|latest| sem.binding(latest).scope == scope)
        && checker.resolves_unambiguously_to_module(func, "pytest")
}
