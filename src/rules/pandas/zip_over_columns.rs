use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprCall, StmtFor};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Loop, collecting_loop, has_name_word, is_arithmetic, is_column, is_dict_name,
    is_repeatable_receiver, is_test_path, method_without_arguments, replacement, single_index,
    substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/zip-over-columns",
    name: "zip-over-columns",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute on whole columns instead of looping over zipped columns.",
};

/// Check a `for` statement or a comprehension.
pub(super) fn check<'a>(checker: &mut Checker<'a>, pass: Loop<'a>) {
    if !checker.is_rule_enabled(&RULE) || is_test_path(checker.path()) {
        return;
    }
    match pass {
        Loop::For(statement) => {
            if let Some(zip) = zipped_columns(checker, &statement.iter) {
                let fix = collected_columns(checker, zip, statement);
                report(checker, zip, fix);
            }
        }
        Loop::Comprehension(expr, clauses) => {
            for clause in clauses {
                if let Some(zip) = zipped_columns(checker, &clause.iter) {
                    let is_whole = clauses.len() == 1 && !clause.is_async && clause.ifs.is_empty();
                    let fix = expr
                        .as_list_comp_expr()
                        .filter(|_| is_whole)
                        .and_then(|list| on_columns(checker, zip, &clause.target, &list.elt))
                        .and_then(|text| replacement(checker, expr.range(), text));
                    report(checker, zip, fix);
                }
            }
        }
    }
}

fn report(checker: &mut Checker<'_>, zip: &ExprCall, fix: Option<Fix>) {
    checker.report_full(
        &RULE,
        RULE.severity,
        zip.range(),
        "A loop over zipped columns runs Python once per row. Compute on whole columns instead, \
         such as df[\"a\"] * df[\"w\"].",
        fix,
    );
}

/// `zip(...)` with nothing but columns, and `strict=` at most.
fn zipped_columns<'a>(checker: &Checker<'_>, iterable: &'a Expr) -> Option<&'a ExprCall> {
    let zip = iterable.as_call_expr()?;
    let (columns, keywords) = (&zip.arguments.args, &zip.arguments.keywords);
    (!columns.is_empty()
        && columns.iter().all(|column| {
            values_owner(column).is_some()
                || matches!(column, Expr::Subscript(label) if is_column(column) && is_frame(checker, &label.value))
        })
        && keywords
            .iter()
            .all(|keyword| keyword.arg.as_ref().is_some_and(|name| name.as_str() == "strict"))
        && checker.semantic().match_builtin_expr(&zip.func, "zip"))
    .then_some(zip)
}

/// `s` in `s.values`, `s.to_numpy()` and `s.tolist()`.
fn values_owner(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::Attribute(attr) if attr.attr.as_str() == "values" => Some(&attr.value),
        _ => match method_without_arguments(expr)? {
            (owner, "to_numpy" | "tolist") => Some(owner),
            _ => None,
        },
    }
}

/// A subscript of a value with another name is more often a list inside a dict.
fn is_frame(checker: &Checker<'_>, expr: &Expr) -> bool {
    has_name_word(expr, &["df", "frame"]) && !is_dict_name(checker, expr)
}

/// `out = []` and a loop that only appends -> `out = (df["a"] * df["w"]).tolist()`.
fn collected_columns<'a>(
    checker: &Checker<'a>,
    zip: &'a ExprCall,
    statement: &'a StmtFor,
) -> Option<Fix> {
    let collected = collecting_loop(checker, statement)?;
    let text = on_columns(checker, zip, &statement.target, collected.value)?;
    replacement(
        checker,
        TextRange::new(collected.empty.start(), statement.end()),
        text,
    )
}

/// Source of `value` on whole columns as a list, when it is arithmetic on the loop variables:
/// `a * w` -> `(df["a"] * df["w"]).tolist()`.
fn on_columns<'a>(
    checker: &Checker<'a>,
    zip: &'a ExprCall,
    target: &'a Expr,
    value: &'a Expr,
) -> Option<String> {
    let names = match target {
        Expr::Tuple(names) => names.elts.as_slice(),
        Expr::List(names) => names.elts.as_slice(),
        _ => return None,
    };
    let columns = columns_of_one_frame(checker, zip)?;
    if names.len() != columns.len() || !names.iter().all(Expr::is_name_expr) {
        return None;
    }
    // The last of two equal names holds the value.
    let column_of = |expr: &Expr| {
        let name = expr.as_name_expr()?;
        names
            .iter()
            .zip(&columns)
            .rfind(|(target, _)| {
                target
                    .as_name_expr()
                    .is_some_and(|target| target.id == name.id)
            })
            .map(|(_, column)| *column)
    };
    if !is_arithmetic(value, &|expr| column_of(expr).is_some()) {
        return None;
    }
    let (text, reads) = substitute(checker, value, |expr| {
        column_of(expr)
            .map(|column| super::parenthesized_if_multiline(checker, column, column.range()))
    });
    match (reads, value) {
        (0, _) => None,
        (_, Expr::Name(_)) => Some(format!("{text}.tolist()")),
        _ => Some(format!("({text}).tolist()")),
    }
}

/// The zipped columns, when all are columns of one frame. Columns of two frames can differ in
/// length, and pandas matches their rows by label where `zip` goes by position.
fn columns_of_one_frame<'a>(checker: &Checker<'_>, zip: &'a ExprCall) -> Option<Vec<&'a Expr>> {
    let columns: Vec<&Expr> = zip
        .arguments
        .args
        .iter()
        .map(|column| values_owner(column).unwrap_or(column))
        .collect();
    let (frame, _) = single_index(columns.first()?)?;
    let is_one_frame = is_frame(checker, frame)
        && columns.iter().all(|column| {
            is_repeatable_receiver(column)
                && matches!(
                    single_index(column),
                    Some((other, Expr::StringLiteral(_)))
                        if ComparableExpr::from(other) == ComparableExpr::from(frame)
                )
        })
        // Another expression for `strict=` can have an effect of its own.
        && zip
            .arguments
            .keywords
            .iter()
            .all(|keyword| keyword.value.is_boolean_literal_expr());
    is_one_frame.then_some(columns)
}
