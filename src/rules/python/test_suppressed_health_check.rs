use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/test-suppressed-health-check",
    name: "test-suppressed-health-check",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not suppress Hypothesis correctness health checks in tests.",
};

const MESSAGE: &str = "This turns off a Hypothesis check of correctness, so the test can pass while it checks the wrong thing. Make the state inside the test for each input, such as with tempfile.TemporaryDirectory(), and drop the suppression.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !super::test_path(checker.path()) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword("suppress_health_check") else {
        return;
    };
    if !any_over_expr(&kw.value, is_unsound_health_check) {
        return;
    }
    let fix = remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, kw.range(), MESSAGE, fix);
}

fn is_unsound_health_check(expr: &Expr) -> bool {
    match expr {
        Expr::Attribute(attr) => {
            matches!(
                attr.attr.as_str(),
                "function_scoped_fixture" | "differing_executors"
            ) && last_identifier(&attr.value) == Some("HealthCheck")
        }
        Expr::Call(call) => {
            if !call.arguments.keywords.is_empty() {
                return false;
            }
            match call.func.as_ref() {
                Expr::Name(name) if name.id == "list" => matches!(
                    call.arguments.args.as_ref(),
                    [arg] if last_identifier(arg) == Some("HealthCheck")
                ),
                Expr::Attribute(attr)
                    if attr.attr.as_str() == "all"
                        && last_identifier(&attr.value) == Some("HealthCheck") =>
                {
                    call.arguments.args.is_empty()
                }
                _ => false,
            }
        }
        _ => false,
    }
}
