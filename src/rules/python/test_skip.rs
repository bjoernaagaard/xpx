use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::name::UnqualifiedName;
use ruff_python_ast::{Decorator, Expr, ExprAttribute, ExprCall, ExprContext, Stmt};
use ruff_python_semantic::ScopeId;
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
const XFAIL_MESSAGE: &str =
    "With strict=False an unexpected pass does not fail the run. Use strict=True to catch it.";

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
    if !matches!(attr.ctx, ExprContext::Load)
        || !super::test_path(checker.path())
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
    if !super::test_path(checker.path()) {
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

fn check_decorators(checker: &mut Checker<'_>, decorators: &[Decorator]) {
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
    let semantic = checker.semantic();
    let skip = attr.attr.as_str() == "skip";
    if checker.eager_head_binding_scope(receiver).is_some() {
        if crate::rules::ambiguous_class_binding(checker, receiver) {
            return false;
        }
        return semantic.matches_qualified_name(receiver, &["pytest", "mark"])
            && checker.resolves_unambiguously_to_module(receiver, "pytest")
            || skip
                && semantic.matches_qualified_name(receiver, &["unittest"])
                && checker.resolves_unambiguously_to_module(receiver, "unittest");
    }

    // A deleted name or a global supplied by another scope isn't an importless snippet.
    let Some(name) = UnqualifiedName::from_expr(receiver) else {
        return false;
    };
    let head = match name.segments() {
        ["pytest", "mark"] => "pytest",
        ["mark"] => "mark",
        ["unittest"] if skip => "unittest",
        _ => return false,
    };
    !checker.externally_rebound(ScopeId::global(), head)
        && !semantic
            .current_scopes()
            .any(|scope| scope.uses_star_imports() || scope.get(head).is_some())
}
