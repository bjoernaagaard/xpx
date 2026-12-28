use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{elementwise_comparison, has_comment, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/builtin-on-array",
    name: "builtin-on-array",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use NumPy operations instead of iterating over arrays in Python.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if call.arguments.len() != 1 || !checker.semantic().match_builtin_expr(&call.func, name) {
        return;
    }
    let Some(value) = call.arguments.find_positional(0) else {
        return;
    };
    let text = checker.slice(value);
    let replacement = match value {
        Expr::Compare(c)
            if matches!(name, "sum" | "min" | "max")
                && elementwise_comparison(c)
                && c.operands
                    .iter()
                    .any(|e| array_namespace(checker, e).is_some()) =>
        {
            format!("({text}).{name}(axis=0)")
        }
        Expr::Call(_) => {
            let Some(np) = array_namespace(checker, value) else {
                return;
            };
            match name {
                "list" => format!("{text}.tolist()"),
                "sorted" => format!("{np}.sort({text})"),
                _ => format!("{text}.{name}(axis=0)"),
            }
        }
        _ => return,
    };
    let message = format!("{name} iterates over the array in Python. Use {replacement}.");
    let fix = (!has_comment(checker, call))
        .then(|| Fix::unsafe_edit(Edit::range_replacement(replacement, call.range())));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn array_namespace<'a>(checker: &Checker<'a>, expr: &Expr) -> Option<&'a str> {
    let attr = numpy_attr(checker, &expr.as_call_expr()?.func)?;
    matches!(
        attr.attr.as_str(),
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
            | "around"
            | "sign"
            | "abs"
            | "absolute"
            | "fabs"
            | "power"
            | "maximum"
            | "minimum"
            | "fmax"
            | "fmin"
            | "clip"
            | "add"
            | "subtract"
            | "multiply"
            | "divide"
            | "true_divide"
            | "floor_divide"
            | "mod"
            | "remainder"
            | "diff"
            | "cumsum"
            | "cumprod"
            | "ravel"
            | "asarray"
            | "array"
            | "arange"
            | "linspace"
            | "concatenate"
            | "hstack"
            | "vstack"
            | "dot"
            | "matmul"
            | "outer"
            | "isnan"
            | "isfinite"
            | "isinf"
            | "logical_and"
            | "logical_or"
            | "logical_not"
            | "logical_xor"
            | "equal"
            | "not_equal"
            | "greater"
            | "greater_equal"
            | "less"
            | "less_equal"
            | "isclose"
    )
    .then(|| checker.slice(&*attr.value))
}
