use super::{numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{ExprCall, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/needless-copy",
    name: "needless-copy",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid copying the same array twice.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(outer) = call.func.as_attribute_expr() else {
        return;
    };
    let Some(inner) = outer.value.as_call_expr() else {
        return;
    };
    let Some(func) = inner.func.as_attribute_expr() else {
        return;
    };
    let (message, fix) = match name {
        "flatten"
            if call.arguments.is_empty()
                && inner.arguments.find_keyword("out").is_none()
                && inner.arguments.find_keyword("copy").is_none()
                && fresh(checker, inner) =>
        {
            (
                "The array is already new. Use ravel() to avoid copying it again.",
                unsafe_replacement(checker, &outer.attr, "ravel".to_owned()),
            )
        }
        "astype"
            if func.attr.as_str() == "copy"
                && inner.arguments.is_empty()
                && call.arguments.find_keyword("copy").is_none() =>
        {
            let receiver =
                parenthesized_range(func.value.as_ref().into(), func.into(), checker.tokens())
                    .unwrap_or_else(|| func.value.range());
            (
                "astype already copies the array. Remove the preceding copy().",
                unsafe_replacement(checker, inner, checker.slice(receiver).to_owned()),
            )
        }
        "copy"
            if call.arguments.is_empty()
                && func.attr.as_str() == "array"
                && one_arg(inner).is_some()
                && numpy_attr(checker, &inner.func).is_some() =>
        {
            (
                "numpy.array already copies its input. Remove the second copy.",
                unsafe_replacement(checker, call, checker.slice(inner).to_owned()),
            )
        }
        _ => return,
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn fresh(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if let Some(func) = numpy_attr(checker, &call.func) {
        return matches!(
            func.attr.as_str(),
            "sqrt"
                | "cbrt"
                | "square"
                | "exp"
                | "exp2"
                | "expm1"
                | "log"
                | "log2"
                | "log10"
                | "log1p"
                | "sin"
                | "cos"
                | "tan"
                | "arcsin"
                | "arccos"
                | "arctan"
                | "arctan2"
                | "hypot"
                | "sinh"
                | "cosh"
                | "tanh"
                | "floor"
                | "ceil"
                | "trunc"
                | "rint"
                | "round"
                | "sign"
                | "abs"
                | "absolute"
                | "fabs"
                | "power"
                | "maximum"
                | "minimum"
                | "clip"
                | "isnan"
                | "isfinite"
                | "isinf"
                | "add"
                | "subtract"
                | "multiply"
                | "divide"
                | "true_divide"
                | "floor_divide"
                | "mod"
                | "remainder"
                | "logical_and"
                | "logical_or"
                | "logical_not"
                | "equal"
                | "not_equal"
                | "greater"
                | "greater_equal"
                | "less"
                | "less_equal"
                | "zeros"
                | "ones"
                | "empty"
                | "full"
                | "zeros_like"
                | "ones_like"
                | "empty_like"
                | "full_like"
                | "arange"
                | "linspace"
                | "logspace"
                | "array"
                | "copy"
                | "concatenate"
                | "stack"
                | "vstack"
                | "hstack"
                | "dstack"
                | "column_stack"
                | "dot"
                | "matmul"
                | "outer"
                | "kron"
                | "tile"
                | "repeat"
                | "sort"
                | "cumsum"
                | "cumprod"
                | "diff"
                | "eye"
                | "identity"
        );
    }
    call.func
        .as_attribute_expr()
        .and_then(|a| numpy_attr(checker, &a.value))
        .is_some_and(|a| a.attr.as_str() == "random")
}
