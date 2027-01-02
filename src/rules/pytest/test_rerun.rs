use ruff_python_ast::{Decorator, Expr, ExprAttribute, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::is_test_path;

pub static RULE: RuleMeta = RuleMeta {
    id: "pytest/test-rerun",
    name: "test-rerun",
    pack: Pack::Pytest,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not rerun flaky tests instead of fixing the underlying failure.",
};

const MESSAGE: &str = "This runs the test again until it passes. Find why it fails some of the time, or delete the test and write down why.";

pub fn check_import(checker: &mut Checker<'_>, stmt: &Stmt) {
    if !is_test_path(checker.path()) {
        return;
    }
    match stmt {
        Stmt::Import(import_stmt)
            if import_stmt
                .names
                .iter()
                .any(|a| a.name.as_str() == "flaky" || a.name.as_str().starts_with("flaky.")) =>
        {
            checker.report(&RULE, import_stmt.range(), MESSAGE);
        }
        Stmt::ImportFrom(import_from)
            if import_from.level == 0
                && import_from
                    .module
                    .as_deref()
                    .is_some_and(|m| m == "flaky" || m.starts_with("flaky.")) =>
        {
            checker.report(&RULE, import_from.range(), MESSAGE);
        }
        _ => {}
    }
}

pub fn check_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    if !is_test_path(checker.path()) || !is_flaky_mark(attr) {
        return;
    }
    if super::is_direct_decorator_target(checker, attr.range()) {
        return;
    }
    checker.report(&RULE, attr.range(), MESSAGE);
}

pub fn check_decorators(checker: &mut Checker<'_>, decorators: &[Decorator]) {
    if !is_test_path(checker.path()) {
        return;
    }
    for dec in decorators {
        let target = match &dec.expression {
            Expr::Call(call) => call.func.as_ref(),
            other => other,
        };
        if let Expr::Attribute(attr) = target
            && is_flaky_mark(attr)
        {
            let fix = super::delete_decorator(checker, dec);
            checker.report_full(&RULE, RULE.severity, dec.range(), MESSAGE, fix);
        }
    }
}

fn is_flaky_mark(attr: &ExprAttribute) -> bool {
    if attr.attr.as_str() != "flaky" {
        return false;
    }
    match attr.value.as_ref() {
        Expr::Name(name) => name.id == "mark",
        Expr::Attribute(inner) => {
            inner.attr.as_str() == "mark"
                && matches!(inner.value.as_ref(), Expr::Name(n) if n.id == "pytest")
        }
        _ => false,
    }
}
