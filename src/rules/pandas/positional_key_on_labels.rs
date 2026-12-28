use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprSubscript, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{method_call, method_without_arguments, range_in_parent, replacement, single_index};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/positional-key-on-labels",
    name: "positional-key-on-labels",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Take the value at a position with `.iloc`, because an integer key is a label.",
};

/// Check `df["k"].value_counts()[0]`, `df.iloc[i][0]`, `df.dtypes[0]` and `df.isna().sum()[0]`.
pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) || !is_whole_number(&subscript.slice) {
        return;
    }
    let series = subscript.value.as_ref();
    let position = checker.slice(subscript.slice.as_ref());
    let (message, fix) = if let Some((frame, row)) = row_of(series) {
        let index = checker.slice(range_in_parent(checker, row, series.into()));
        let text = format!("{}[{index}, {position}]", checker.slice(frame));
        (
            format!(
                "A row is a Series labelled by the column names, and an integer key is a label on \
                 pandas 3, so this raises KeyError unless a column is named {position}. Write \
                 {text}."
            ),
            replacement(checker, subscript.range(), text),
        )
    } else {
        let message = if is_value_counts(series) {
            format!(
                "An integer key on a Series is a label on pandas 3, and value_counts labels its \
                 rows with the values, so this raises KeyError unless {position} is one of the \
                 values. For the count at that position write .iloc[{position}]."
            )
        } else if is_labelled_by_columns(series) {
            format!(
                "This Series is labelled by the column names, and an integer key is a label on \
                 pandas 3, so this raises KeyError unless a column is named {position}. Write \
                 {}.iloc[{position}].",
                checker.slice(series)
            )
        } else {
            return;
        };
        let end = range_in_parent(checker, series, subscript.into()).end();
        (
            message,
            Some(Fix::unsafe_edit(Edit::insertion(".iloc".to_string(), end))),
        )
    };
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// Returns `true` for `0` and `-1`.
fn is_whole_number(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(number) => matches!(number.value, Number::Int(_)),
        Expr::UnaryOp(unary) => {
            unary.op == UnaryOp::USub
                && unary.operand.is_number_literal_expr()
                && is_whole_number(&unary.operand)
        }
        _ => false,
    }
}

/// `df.iloc` and `i` in `df.iloc[i]`, where `i` is one row and not a slice or a list.
fn row_of(series: &Expr) -> Option<(&Expr, &Expr)> {
    let (iloc, row) = single_index(series)?;
    let is_row = match row {
        Expr::NumberLiteral(number) => matches!(number.value, Number::Int(_)),
        Expr::Name(_) => true,
        Expr::UnaryOp(unary) => unary.op != UnaryOp::Not,
        _ => false,
    };
    (is_row && matches!(iloc, Expr::Attribute(attr) if attr.attr.as_str() == "iloc"))
        .then_some((iloc, row))
}

fn is_value_counts(series: &Expr) -> bool {
    method_call(series).is_some_and(|(attr, _)| attr.attr.as_str() == "value_counts")
}

/// `df.dtypes` or a reduction without arguments, such as `df.sum()`.
fn is_labelled_by_columns(series: &Expr) -> bool {
    if let Expr::Attribute(attr) = series {
        return attr.attr.as_str() == "dtypes";
    }
    method_without_arguments(series).is_some_and(|(_, method)| {
        matches!(
            method,
            "sum"
                | "mean"
                | "median"
                | "min"
                | "max"
                | "std"
                | "var"
                | "count"
                | "nunique"
                | "idxmax"
                | "idxmin"
                | "any"
                | "all"
        )
    })
}
