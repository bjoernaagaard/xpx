use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Decorator, Expr, ExprAttribute, ExprCall, ExprContext, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, is_test_path};

pub static RULE: RuleMeta = RuleMeta {
    id: "pytest/test-skip",
    name: "test-skip",
    pack: Pack::Pytest,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not unconditionally skip tests or use non-strict xfail.",
};

const SKIP_MESSAGE: &str =
    "This test never runs. Fix what makes it fail, or delete the test and write down why.";
const XFAIL_MESSAGE: &str =
    "With strict=False an unexpected pass does not fail the run. Use strict=True to catch it.";

pub fn check_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    if !matches!(attr.ctx, ExprContext::Load)
        || !is_test_path(checker.path())
        || checker
            .path()
            .file_name()
            .is_some_and(|name| name == "conftest.py")
        || super::is_direct_decorator_target(checker, attr.range())
        || is_conditional_skip_context(checker)
        || !is_marker_receiver(checker, attr)
    {
        return;
    }
    checker.report(&RULE, attr.range(), SKIP_MESSAGE);
}

fn is_conditional_skip_context(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    sem.current_expressions()
        .skip(1)
        .any(|expr| matches!(expr, Expr::If(_)))
        || sem
            .current_statements()
            .skip(1)
            .any(|stmt| matches!(stmt, Stmt::If(_) | Stmt::Try(_) | Stmt::Match(_)))
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    if !is_test_path(checker.path()) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword("strict") else {
        return;
    };
    let Expr::BooleanLiteral(flag) = &kw.value else {
        return;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if flag.value || !is_marker_receiver(checker, attr) {
        return;
    }
    let fix = Fix::unsafe_edit(Edit::range_replacement("True".to_owned(), kw.value.range()));
    checker.report_full(&RULE, RULE.severity, call.range(), XFAIL_MESSAGE, Some(fix));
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
            && attr.attr.as_str() == "skip"
            && is_marker_receiver(checker, attr)
        {
            let fix = super::delete_decorator(checker, dec);
            checker.report_full(&RULE, RULE.severity, dec.range(), SKIP_MESSAGE, fix);
        }
    }
}

fn is_marker_receiver(checker: &Checker<'_>, attr: &ExprAttribute) -> bool {
    let receiver = attr.value.as_ref();
    let resolves_to = |module: &str, path: &[&str]| {
        checker.semantic().matches_qualified_name(receiver, path)
            && checker.resolves_unambiguously_to_module(receiver, module)
    };
    !ambiguous_class_binding(checker, receiver)
        && (resolves_to("pytest", &["pytest", "mark"])
            || attr.attr.as_str() == "skip" && resolves_to("unittest", &["unittest"]))
}
