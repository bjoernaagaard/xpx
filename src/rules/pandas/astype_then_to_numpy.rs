use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, method_call, method_suffix_range, qualified_in, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/astype-then-to-numpy",
    name: "astype-then-to-numpy",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the dtype to `to_numpy` instead of building a Series with `astype` first.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !call.arguments.is_empty() {
        return;
    }
    let Expr::Attribute(to_numpy) = call.func.as_ref() else {
        return;
    };
    let Some((astype, arguments)) = method_call(&to_numpy.value) else {
        return;
    };
    let dtype = match (arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ([dtype], []) => dtype,
        ([], [keyword]) if keyword.arg.as_deref() == Some("dtype") => &keyword.value,
        _ => return,
    };
    // A dict gives each column of a frame its own dtype, which `to_numpy` cannot do.
    if astype.attr.as_str() != "astype"
        || matches!(dtype, Expr::Starred(_) | Expr::Dict(_) | Expr::DictComp(_))
        || is_text_dtype(checker, dtype)
    {
        return;
    }

    let receiver = value_range(checker, astype);
    let dtype_source = checker.slice(dtype);
    let message = format!(
        "astype builds a Series only to take its values. Pass the dtype to to_numpy, as in \
         {}.to_numpy(dtype={dtype_source}).",
        checker.slice(receiver)
    );
    let dropped = to_numpy
        .value
        .as_call_expr()
        .and_then(|astype_call| method_suffix_range(checker, astype_call));
    let fix = dropped.and_then(|dropped| {
        let can_fix = !is_pandas_only_dtype(checker, dtype)
            && !has_comment(checker, dropped)
            && !has_comment(checker, call.arguments.range());
        can_fix.then(|| {
            Fix::unsafe_edits(
                Edit::range_deletion(dropped),
                [Edit::range_replacement(
                    format!("(dtype={dtype_source})"),
                    call.arguments.range(),
                )],
            )
        })
    });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Returns `true` for a text dtype, for which `astype` and `to_numpy` give different values.
fn is_text_dtype<'a>(checker: &Checker<'a>, dtype: &'a Expr) -> bool {
    match dtype {
        Expr::StringLiteral(name) => {
            let name = name.value.to_str().trim_start_matches(['<', '>', '=', '|']);
            let word = name.split(|c: char| !c.is_alphanumeric()).next();
            word.is_some_and(|word| {
                matches!(word, "str" | "string")
                    || word
                        .strip_prefix(['U', 'S'])
                        .is_some_and(|size| size.chars().all(|c| c.is_ascii_digit()))
            })
        }
        Expr::Call(call) => qualified_in(checker, &call.func, "pandas")
            .is_some_and(|name| name.segments() == ["pandas", "StringDtype"]),
        _ => {
            let semantic = checker.semantic();
            semantic.match_builtin_expr(dtype, "str")
                || semantic.match_builtin_expr(dtype, "bytes")
                || qualified_in(checker, dtype, "numpy")
                    .is_some_and(|name| matches!(name.segments(), ["numpy", "str_" | "bytes_"]))
        }
    }
}

/// Returns `true` for a dtype that `NumPy` does not have, so `to_numpy` raises `TypeError` for it.
fn is_pandas_only_dtype<'a>(checker: &Checker<'a>, dtype: &'a Expr) -> bool {
    match dtype {
        Expr::StringLiteral(name) => {
            let name = name.value.to_str();
            matches!(name, "category" | "boolean")
                || name.contains('[')
                    && !name.starts_with("datetime64[")
                    && !name.starts_with("timedelta64[")
                || name.contains(", ")
                || ["Int", "UInt", "Float", "Sparse"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
        }
        Expr::Call(call) => qualified_in(checker, &call.func, "pandas").is_some(),
        _ => qualified_in(checker, dtype, "pandas").is_some(),
    }
}
