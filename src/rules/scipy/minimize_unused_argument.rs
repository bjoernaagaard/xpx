use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/minimize-unused-argument",
    name: "minimize-unused-argument",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Remove arguments ignored by the selected minimize method.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, method: &str) {
    for keyword in &call.arguments.keywords {
        let Some(name) = keyword.arg.as_deref() else {
            continue;
        };
        if !ignored(method, name)
            || matches!(
                checker.slice(&keyword.value),
                "None" | "False" | "()" | "[]" | "{}"
            )
        {
            continue;
        }
        let fix =
            remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, keyword.range(),
            format!("The {method} solver ignores {name}= and issues a RuntimeWarning. Remove it or choose a solver that supports it."), fix);
    }
}

fn ignored(method: &str, name: &str) -> bool {
    match name {
        "jac" => matches!(method, "nelder-mead" | "powell" | "cobyla" | "cobyqa"),
        "hess" => !matches!(
            method,
            "newton-cg" | "dogleg" | "trust-ncg" | "trust-constr" | "trust-krylov" | "trust-exact"
        ),
        "hessp" => !matches!(
            method,
            "newton-cg" | "trust-ncg" | "trust-constr" | "trust-krylov"
        ),
        "constraints" => !matches!(method, "cobyla" | "cobyqa" | "slsqp" | "trust-constr"),
        "bounds" => !matches!(
            method,
            "nelder-mead"
                | "powell"
                | "l-bfgs-b"
                | "cobyla"
                | "cobyqa"
                | "slsqp"
                | "tnc"
                | "trust-constr"
        ),
        _ => false,
    }
}
