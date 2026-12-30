use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprSlice, ExprSubscript, UnaryOp};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, is_integer_literal, is_pandas_function, last_argument_range,
    lists_every_argument, method_suffix_range, range_in_parent, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/read-then-head",
    name: "read-then-head",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `nrows=` to `read_csv` instead of parsing the whole file for a few rows.",
};

/// Check `pd.read_csv(path).head(1000)` and `pd.read_csv(path).head()`.
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(head) = call.func.as_ref() else {
        return;
    };
    let Some(read) = whole_read(checker, head) else {
        return;
    };
    let arguments = &call.arguments;
    let (rows, can_fix_arg, message) = if arguments.is_empty() {
        (
            "5",
            true,
            format!(
                "This reads and parses the whole file and keeps the first 5 rows. Write {}.",
                with_nrows(checker, read, "5")
            ),
        )
    } else {
        let Some(rows_expr) = arguments
            .find_argument_value("n", 0)
            .filter(|rows| arguments.len() == 1 && !is_negative(rows))
        else {
            return;
        };
        let valid_kw_value = !rows_expr.is_starred_expr()
            && !matches!(rows_expr, Expr::Generator(g) if !g.parenthesized);
        let rows = checker.slice(range_in_parent(checker, rows_expr, arguments.into()));
        (
            rows,
            valid_kw_value,
            format!(
                "This reads and parses the whole file and keeps {rows} rows. Pass nrows={rows} to \
                 read_csv."
            ),
        )
    };
    let fix = (can_fix_arg && method_suffix_range(checker, call).is_some())
        .then(|| stop_after(checker, head, read, rows, call.end()))
        .flatten();
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Check `pd.read_csv(path).iloc[:1000]`.
pub fn check_subscript<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (
        Expr::Attribute(iloc),
        Expr::Slice(ExprSlice {
            lower: None,
            upper: Some(rows),
            step: None,
            ..
        }),
    ) = (subscript.value.as_ref(), subscript.slice.as_ref())
    else {
        return;
    };
    if iloc.attr.as_str() != "iloc" || is_negative(rows) {
        return;
    }
    let Some(read) = whole_read(checker, iloc) else {
        return;
    };
    let (message, fix) = if is_integer_literal(rows) {
        let rows = checker.slice(rows.as_ref());
        let unparenthesized =
            range_in_parent(checker, &subscript.value, subscript.into()) == subscript.value.range();
        (
            format!(
                "This reads and parses the whole file and keeps the first {rows} rows. Write {}.",
                with_nrows(checker, read, rows)
            ),
            unparenthesized
                .then(|| stop_after(checker, iloc, read, rows, subscript.end()))
                .flatten(),
        )
    } else {
        (
            "This reads and parses the whole file and keeps the first rows. Pass nrows to read_csv."
                .to_string(),
            None,
        )
    };
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// `pd.read_csv(...)` in `pd.read_csv(...).member`, unless it already reads a part of the file.
fn whole_read<'a>(checker: &Checker<'a>, member: &'a ExprAttribute) -> Option<&'a ExprCall> {
    let read = member.value.as_call_expr()?;
    (is_pandas_function(checker, &read.func, "read_csv")
        && ["nrows", "chunksize", "iterator"]
            .iter()
            .all(|name| read.arguments.find_keyword(name).is_none()))
    .then_some(read)
}

/// `head(-5)` and `iloc[:-5]` drop the last rows, which `nrows` cannot do.
fn is_negative(rows: &Expr) -> bool {
    matches!(rows, Expr::UnaryOp(unary) if unary.op == UnaryOp::USub)
}

/// Source of the read with `nrows=` after its arguments.
fn with_nrows(checker: &Checker<'_>, read: &ExprCall, rows: &str) -> String {
    let arguments = last_argument_range(checker, &read.arguments).map_or("", |last| {
        checker.slice(TextRange::new(
            read.arguments.inner_range().start(),
            last.end(),
        ))
    });
    let separator = if arguments.is_empty() { "" } else { ", " };
    format!(
        "{}({arguments}{separator}nrows={rows})",
        checker.slice(read.func.as_ref())
    )
}

/// Pass `nrows=` to the read and delete the member after it, up to `end`.
fn stop_after(
    checker: &Checker<'_>,
    member: &ExprAttribute,
    read: &ExprCall,
    rows: &str,
    end: TextSize,
) -> Option<Fix> {
    // The reader refuses `skipfooter` together with `nrows`.
    if !lists_every_argument(&read.arguments) || read.arguments.find_keyword("skipfooter").is_some()
    {
        return None;
    }
    let rest = TextRange::new(value_range(checker, member).end(), end);
    add_argument(checker, read, &format!("nrows={rows}"), rest)
}
