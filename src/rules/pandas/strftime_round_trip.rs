use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{CmpOp, Expr, ExprCall, ExprCompare};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, chain_edit, formatted_dates, has_bare_line_break, is_column, is_pandas_function,
    isolated_module_member, range_in_parent, report_rewrite, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/strftime-round-trip",
    name: "strftime-round-trip",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop the time of a date with `normalize` or `floor` instead of a round trip as text.",
};

/// Check `pd.to_datetime(df["time"].dt.strftime("%Y-%m-%d"))`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !is_pandas_function(checker, &call.func, "to_datetime") {
        return;
    }
    let ([text], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let Some((strftime, Expr::StringLiteral(format))) = formatted_dates(text) else {
        return;
    };
    let (dropped, method) = match format.value.to_str() {
        "%Y-%m-%d" => ("time", "normalize()"),
        "%Y-%m-%d %H" | "%Y-%m-%d %H:00" | "%Y-%m-%d %H:00:00" => ("minutes", "floor(\"h\")"),
        _ => return,
    };
    let code = format!("{}.{method}", checker.slice(value_range(checker, strftime)));
    let message = format!(
        "This formats every date as text and parses the text again to drop the {dropped}. Call \
         {code}."
    );
    // A line break in the column can need the brackets of the call.
    let code = if has_bare_line_break(checker, text) {
        format!("({code})")
    } else {
        code
    };
    report_rewrite(checker, &RULE, call, message, Some(Rewrite::from(code)));
}

/// Check `df["time"].dt.strftime("%Y-%m-%d") == day`.
pub fn check_compare<'a>(checker: &mut Checker<'a>, compare: &'a ExprCompare) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let ([op @ (CmpOp::Eq | CmpOp::NotEq)], [text, day]) =
        (compare.ops.as_ref(), compare.operands.as_ref())
    else {
        return;
    };
    let Some((strftime, Expr::StringLiteral(format))) = formatted_dates(text) else {
        return;
    };
    if format.value.to_str() != "%Y-%m-%d" {
        return;
    }
    let day_range = range_in_parent(checker, day, compare.into());
    let message = format!(
        "This formats every date as text to compare it with one day. Write {}.normalize() {} \
         pd.Timestamp({}).",
        checker.slice(value_range(checker, strftime)),
        op.as_str(),
        checker.slice(day_range)
    );
    // `pd.Timestamp` takes one day and not a column of days.
    let fix = (!is_column(day) && formatted_dates(day).is_none())
        .then(|| {
            let normalize = chain_edit(checker, strftime, text.end(), "normalize()".to_string())?;
            let (timestamp, import) = isolated_module_member(checker, "pandas", "pd", "Timestamp")?;
            Some(
                Fix::unsafe_edits(
                    normalize,
                    import.edit.into_iter().chain([
                        Edit::insertion(format!("{timestamp}("), day_range.start()),
                        Edit::insertion(")".to_string(), day_range.end()),
                    ]),
                )
                .isolate(import.isolation),
            )
        })
        .flatten();
    checker.report_full(&RULE, RULE.severity, compare.range(), message, fix);
}
