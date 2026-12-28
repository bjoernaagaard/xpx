use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Decorator, Expr, ExprAttribute, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/test-skip",
    name: "test-skip",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not unconditionally skip tests or use non-strict xfail.",
};

const SKIP_MESSAGE: &str =
    "This test never runs. Fix what makes it fail, or delete the test and write down why.";
const XFAIL_MESSAGE: &str = "This test may fail and the run still passes. Fix what makes it fail, or delete the test and write down why.";

pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    if !super::test_path(checker.path()) {
        return;
    }
    let decorators = match stmt {
        Stmt::FunctionDef(func) => func.decorator_list.as_slice(),
        Stmt::ClassDef(cls) => cls.decorator_list.as_slice(),
        _ => return,
    };
    check_decorators(checker, decorators);
}

pub fn check_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    if !super::test_path(checker.path()) || !is_skip_mark(attr) {
        return;
    }
    if super::is_direct_decorator_target(checker, attr.range()) {
        return;
    }
    checker.report(&RULE, attr.range(), SKIP_MESSAGE);
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    if !super::test_path(checker.path()) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword("strict") else {
        return;
    };
    let Expr::BooleanLiteral(flag) = &kw.value else {
        return;
    };
    if flag.value {
        return;
    }
    let fix = Fix::unsafe_edit(Edit::range_replacement("True".to_owned(), kw.value.range()));
    checker.report_full(&RULE, RULE.severity, call.range(), XFAIL_MESSAGE, Some(fix));
}

fn check_decorators(checker: &mut Checker<'_>, decorators: &[Decorator]) {
    for dec in decorators {
        let target = match &dec.expression {
            Expr::Call(call) => call.func.as_ref(),
            other => other,
        };
        if let Expr::Attribute(attr) = target
            && is_skip_mark(attr)
        {
            let fix = super::delete_decorator(checker, dec);
            checker.report_full(&RULE, RULE.severity, dec.range(), SKIP_MESSAGE, fix);
        }
    }
}

fn is_skip_mark(attr: &ExprAttribute) -> bool {
    if attr.attr.as_str() != "skip" {
        return false;
    }
    match attr.value.as_ref() {
        Expr::Name(name) => matches!(name.id.as_str(), "mark" | "unittest"),
        Expr::Attribute(inner) => {
            inner.attr.as_str() == "mark"
                && matches!(inner.value.as_ref(), Expr::Name(n) if n.id == "pytest")
        }
        _ => false,
    }
}
