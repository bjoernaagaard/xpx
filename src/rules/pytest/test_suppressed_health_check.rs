use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{builtin_argument, is_test_path, is_unshadowed_builtin, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pytest/test-suppressed-health-check",
    name: "test-suppressed-health-check",
    pack: Pack::Pytest,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not suppress Hypothesis correctness health checks in tests.",
};

const MESSAGE: &str = "Suppressing this Hypothesis correctness check can hide invalid test results. Review fixture state or executor differences before removing the suppression.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(kw) = call.arguments.find_keyword("suppress_health_check") else {
        return;
    };
    if !is_test_path(checker.path())
        || !matches_hypothesis(checker, &call.func, &["hypothesis", "settings"])
    {
        return;
    }
    let elements = match &kw.value {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        Expr::Set(set) => &set.elts,
        value if suppresses_all(checker, value) => {
            checker.report_full(&RULE, RULE.severity, kw.range(), MESSAGE, None);
            return;
        }
        _ => return,
    };
    let targeted = elements
        .iter()
        .filter(|expr| is_targeted(checker, expr))
        .count();
    if targeted == 0 {
        return;
    }
    let fix = if targeted == elements.len() && lists_every_argument(&call.arguments) {
        remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
            .map(Fix::unsafe_edit)
    } else {
        None
    };
    checker.report_full(&RULE, RULE.severity, kw.range(), MESSAGE, fix);
}

fn matches_hypothesis(checker: &Checker<'_>, expr: &Expr, path: &[&str]) -> bool {
    checker.resolves_unambiguously_to_module(expr, "hypothesis")
        && checker.semantic().matches_qualified_name(expr, path)
}

fn is_targeted(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Some(name) = checker.semantic().resolve_qualified_name(expr) else {
        return false;
    };
    matches!(
        name.segments(),
        [
            "hypothesis",
            "HealthCheck",
            "function_scoped_fixture" | "differing_executors"
        ]
    ) && checker.resolves_unambiguously_to_module(expr, "hypothesis")
}

fn suppresses_all(checker: &Checker<'_>, value: &Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    if let Some(arg) = builtin_argument(checker, value, "list") {
        let builtin = matches!(call.func.as_ref(), Expr::Name(name) if name.id == "list")
            && is_unshadowed_builtin(checker, "list");
        return (builtin || checker.resolves_unambiguously_to_module(&call.func, "builtins"))
            && matches_hypothesis(checker, arg, &["hypothesis", "HealthCheck"]);
    }
    call.arguments.is_empty()
        && matches_hypothesis(checker, &call.func, &["hypothesis", "HealthCheck", "all"])
}
