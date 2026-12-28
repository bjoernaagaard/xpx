use super::{linalg, numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/log-of-det",
    name: "log-of-det",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute logarithmic determinants with numpy.linalg.slogdet.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(mut det) = one_arg(call).and_then(ruff_python_ast::Expr::as_call_expr) else {
        return;
    };
    if numpy_attr(checker, &call.func).is_none() {
        return;
    }
    if numpy_attr(checker, &det.func).is_some_and(|a| a.attr.as_str() == "abs") {
        let Some(inner) = one_arg(det).and_then(ruff_python_ast::Expr::as_call_expr) else {
            return;
        };
        det = inner;
    }
    let Some(attr) = linalg(checker, det) else {
        return;
    };
    if attr.attr.as_str() != "det" || one_arg(det).is_none() {
        return;
    }
    let text = format!(
        "{}.slogdet{}.logabsdet",
        checker.slice(&*attr.value),
        checker.slice(&det.arguments)
    );
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "The determinant can overflow or underflow before taking its log. On NumPy 2.0 or later use numpy.linalg.slogdet(...).logabsdet.",
        unsafe_replacement(checker, call, text),
    );
}
