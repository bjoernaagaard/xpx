use super::{minus_one, numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprSubscript;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/reduce-last",
    name: "reduce-last",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Reduce arrays directly when only the last cumulative value is used.",
};

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    if !minus_one(checker, &sub.slice) {
        return;
    }
    let Some(call) = sub.value.as_call_expr() else {
        return;
    };
    let Some(func) = numpy_attr(checker, &call.func) else {
        return;
    };
    let op = match func.attr.as_str() {
        "cumsum" => "sum",
        "cumprod" => "prod",
        _ => return,
    };
    if one_arg(call).is_none() {
        return;
    }
    let np = checker.slice(&*func.value);
    let args = checker.slice(&call.arguments);
    checker.report_full(
        &RULE,
        RULE.severity,
        sub.range(),
        format!("Use {np}.{op} directly to avoid building the cumulative array."),
        unsafe_replacement(checker, sub, format!("{np}.{op}{args}")),
    );
}
