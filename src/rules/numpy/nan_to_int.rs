use super::{numpy_attr, numpy_nan, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/nan-to-int",
    name: "nan-to-int",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid converting arrays with NaN values to integers.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    let Some(fill) = attr.value.as_call_expr() else {
        return;
    };
    let Some(dtype) = call.arguments.find_positional(0) else {
        return;
    };
    if !integer(checker, dtype)
        || !numpy_attr(checker, &fill.func).is_some_and(|a| {
            matches!(
                a.attr.as_str(),
                "where" | "full" | "full_like" | "array" | "asarray" | "select"
            )
        })
        || !any_over_expr(&attr.value, |e| numpy_nan(checker, e).is_some())
    {
        return;
    }
    let fix = if call.arguments.len() == 1 {
        unsafe_replacement(checker, call, checker.slice(fill).to_owned())
    } else {
        None
    };
    checker.report_full(&RULE,RULE.severity,call.range(),"NaN cannot be represented as an integer. Keep the floating array or replace NaN before casting.",fix);
}

fn integer(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => checker.semantic().match_builtin_expr(expr, "int"),
        Expr::StringLiteral(s) => s
            .value
            .to_str()
            .strip_prefix('u')
            .unwrap_or(s.value.to_str())
            .strip_prefix("int")
            .is_some_and(|tail| tail.bytes().all(|b| b.is_ascii_digit())),
        _ => numpy_attr(checker, expr).is_some_and(|a| {
            matches!(
                a.attr.as_str(),
                "int_"
                    | "intp"
                    | "uintp"
                    | "int8"
                    | "int16"
                    | "int32"
                    | "int64"
                    | "uint8"
                    | "uint16"
                    | "uint32"
                    | "uint64"
            )
        }),
    }
}
