use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{chain_replacement, formatted_dates, numpy_member, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/strftime-date-part",
    name: "strftime-date-part",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Read a part of a date through `.dt` instead of formatting the date as text.",
};

/// Check `df["time"].dt.strftime("%Y").astype(int)` and `df["time"].dt.strftime("%A")`.
///
/// `call` is a call to `astype` or `strftime`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(method) = call.func.as_ref() else {
        return;
    };
    let is_cast = method.attr.as_str() == "astype";
    let formatted = if is_cast {
        is_integer_cast(checker, call).then_some(method.value.as_ref())
    } else {
        checker.semantic().current_expression()
    };
    let Some((strftime, Expr::StringLiteral(format))) = formatted.and_then(formatted_dates) else {
        return;
    };
    let format = format.value.to_str();
    let part = match (is_cast, format) {
        (true, "%Y") => "year",
        (true, "%m") => "month",
        (true, "%H") => "hour",
        (true, "%j") => "dayofyear",
        (false, "%A") => "day_name()",
        (false, "%B") => "month_name()",
        _ => return,
    };
    let dates = checker.slice(value_range(checker, strftime));
    let message = if is_cast {
        format!(
            "This formats every date as text and parses the text back into a number. Read the \
             part with {dates}.{part}."
        )
    } else {
        format!("strftime(\"{format}\") formats one date at a time in Python. Call {dates}.{part}.")
    };
    let fix = chain_replacement(checker, strftime, call.end(), part.to_string());
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// `astype(int)`, `astype("int64")` or `astype(np.int32)`.
fn is_integer_cast<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    let ([dtype], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return false;
    };
    match dtype {
        Expr::StringLiteral(name) => matches!(name.value.to_str(), "int" | "int32" | "int64"),
        _ => {
            checker.semantic().match_builtin_expr(dtype, "int")
                || matches!(numpy_member(checker, dtype), Some("int32" | "int64"))
        }
    }
}
