use super::{argument_range, numpy_attr, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/power-half",
    name: "power-half",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use numpy.sqrt for a power of one half.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [base, exponent] = &*call.arguments.args else {
        return;
    };
    if !call.arguments.keywords.is_empty()
        || base.is_starred_expr()
        || !matches!(checker.slice(exponent), "0.5" | ".5")
    {
        return;
    }
    let Some(func) = numpy_attr(checker, &call.func) else {
        return;
    };
    let np = checker.slice(&*func.value);
    let value = checker.slice(argument_range(checker, base, &call.arguments));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Use sqrt for a square root instead of the general power function.",
        unsafe_replacement(checker, call, format!("{np}.sqrt({value})")),
    );
}
