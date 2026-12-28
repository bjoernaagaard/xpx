use super::{numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/log-of-product",
    name: "log-of-product",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Sum logarithms to avoid overflow or underflow in a product.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Call(product)) = one_arg(call) else {
        return;
    };
    if one_arg(product).is_none()
        || numpy_attr(checker, &product.func).is_none_or(|a| a.attr.as_str() != "prod")
    {
        return;
    }
    let Some(log) = numpy_attr(checker, &call.func) else {
        return;
    };
    let np = checker.slice(&*log.value);
    let text = format!("{np}.sum({np}.log{})", checker.slice(&product.arguments));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "The product can overflow or underflow before taking its log. For positive factors, sum their logarithms instead.",
        unsafe_replacement(checker, call, text),
    );
}
