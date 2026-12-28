use super::{argument_range, numpy_attr, one_arg, same, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/unpackbits-popcount",
    name: "unpackbits-popcount",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Count set bits directly with numpy.bitwise_count.",
};

pub fn check(checker: &mut Checker<'_>, c: &ExprCall, name: &str) {
    let Some(func) = c.func.as_attribute_expr() else {
        return;
    };
    let method = name == "sum" && func.value.is_call_expr();
    let bits = if method {
        func.value.as_call_expr()
    } else {
        c.arguments.find_positional(0).and_then(Expr::as_call_expr)
    };
    let Some(bits) = bits else { return };
    let Some(unpack) = numpy_attr(checker, &bits.func) else {
        return;
    };
    if unpack.attr.as_str() != "unpackbits"
        || (!method
            && (!same(&func.value, &unpack.value) || numpy_attr(checker, &c.func).is_none()))
    {
        return;
    }
    let fix = if c.arguments.len() == usize::from(!method) {
        one_arg(bits).and_then(|input| {
            let value = match byte_view(checker, input, &unpack.value) {
                Some(Expr::Yield(_) | Expr::YieldFrom(_)) => return None,
                Some(x) => checker.slice(x),
                None => checker.slice(argument_range(checker, input, &bits.arguments)),
            };
            let np = checker.slice(&*unpack.value);
            unsafe_replacement(checker, c, format!("{np}.bitwise_count({value}).sum()"))
        })
    } else {
        None
    };
    checker.report_full(&RULE,RULE.severity,c.range(),"Use numpy.bitwise_count on NumPy 2 or later to count set bits without unpacking each byte. Sum along the required axes.",fix);
}

fn byte_view<'a>(checker: &Checker<'_>, input: &'a Expr, np: &Expr) -> Option<&'a Expr> {
    let view = input.as_call_expr()?;
    let func = view.func.as_attribute_expr()?;
    let dtype = numpy_attr(checker, one_arg(view)?)?;
    (func.attr.as_str() == "view" && dtype.attr.as_str() == "uint8" && same(np, &dtype.value))
        .then_some(&func.value)
}
