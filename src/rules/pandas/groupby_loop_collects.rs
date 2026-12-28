use std::fmt::Write as _;

use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprStringLiteral, Stmt, StmtFor};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    collecting_loop, is_identifier, is_name, is_pandas_function, method_call,
    method_without_arguments, reads_of_local, replacement, single_index, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-loop-collects",
    name: "groupby-loop-collects",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use named aggregation instead of a loop that appends one summary for each group.",
};

/// Check a `for` statement.
pub fn check<'a>(checker: &mut Checker<'a>, statement: &'a StmtFor) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let grouped = single_index(&statement.iter).map_or(&*statement.iter, |(grouped, _)| grouped);
    let Some((groupby, _)) = method_call(grouped) else {
        return;
    };
    if groupby.attr.as_str() != "groupby"
        || !any_over_body(&statement.body, appends_reduction)
        || checker.resolves_unambiguously_to_module(&groupby.value, "itertools")
    {
        return;
    }
    let message = format!(
        "This loop appends one summary per group. Use named aggregation, as in \
         {}.groupby(key).agg(mean_price=(\"price\", \"mean\"), rows=(\"price\", \"size\")), which \
         returns one row per group.",
        checker.slice(value_range(checker, groupby))
    );
    let fix = named_aggregation(checker, statement);
    checker.report_full(&RULE, RULE.severity, statement.range(), message, fix);
}

/// Returns `true` for `rows.append(...)` with a call such as `part["a"].mean()` in the arguments.
fn appends_reduction(expr: &Expr) -> bool {
    method_call(expr).is_some_and(|(append, arguments)| {
        append.attr.as_str() == "append"
            && arguments
                .iter_source_order()
                .any(|argument| any_over_expr(argument.value(), is_reduction_call))
    })
}

fn is_reduction_call(expr: &Expr) -> bool {
    method_call(expr).is_some_and(|(attr, _)| {
        let method = attr.attr.as_str();
        is_reduction(method) || matches!(method, "size" | "quantile")
    })
}

/// Methods without required arguments that `agg` knows by the same name.
fn is_reduction(method: &str) -> bool {
    matches!(
        method,
        "mean" | "median" | "sum" | "min" | "max" | "std" | "var" | "count" | "nunique"
    )
}

/// Replace `rows = []`, the loop and `pd.DataFrame(rows, columns=[...])` with one `agg`.
///
/// Each appended row must be a tuple of the key and reductions of single columns.
fn named_aggregation<'a>(checker: &Checker<'a>, statement: &'a StmtFor) -> Option<Fix> {
    let collected = collecting_loop(checker, statement)?;
    let (groupby, keys) = method_call(&statement.iter)?;
    let [Expr::StringLiteral(key)] = keys.args.as_ref() else {
        return None;
    };
    let Expr::Tuple(target) = statement.target.as_ref() else {
        return None;
    };
    let ([Expr::Name(group), Expr::Name(part)], Expr::Tuple(row)) =
        (target.elts.as_slice(), collected.value)
    else {
        return None;
    };
    let next = collected.next?;
    let frame = returned_or_assigned(next)?.as_call_expr()?;
    let labels = column_labels(checker, frame, collected.list)?;
    let ([first, reductions @ ..], [key_label, labels @ ..]) =
        (row.elts.as_slice(), labels.as_slice())
    else {
        return None;
    };
    if !is_name(first, group.id.as_str())
        || key_label.value.to_str() != key.value.to_str()
        || reductions.len() != labels.len()
        || !keeps_groups(keys)
        // The list is read by the `append` and the frame only.
        || reads_of_local(checker, collected.list)?.len() != 2
    {
        return None;
    }

    let reductions: Vec<Reduction<'a>> = reductions
        .iter()
        .map(|value| Reduction::from_expr(checker, value, part.id.as_str()))
        .collect::<Option<_>>()?;
    let first_column = reductions.iter().find_map(|reduction| reduction.column)?;

    let newline = checker.stylist().line_ending().as_str();
    let indentation = indentation_at_offset(collected.start.start(), checker.source())?;
    let mut text = format!(
        "{}{}.groupby(",
        checker.slice(TextRange::new(next.start(), frame.start())),
        checker.slice(value_range(checker, groupby))
    );
    for argument in keys.iter_source_order() {
        write!(text, "{}, ", checker.slice(argument.range())).ok()?;
    }
    text.push_str("as_index=False).agg(");
    let mut names = vec![key.value.to_str()];
    for (label, reduction) in labels.iter().zip(&reductions) {
        let name = label.value.to_str();
        if !is_identifier(name)
            || names.contains(&name)
            || matches!(name, "self" | "func" | "engine" | "engine_kwargs")
        {
            return None;
        }
        names.push(name);
        write!(
            text,
            "{newline}{indentation}{}{name}=({}, \"{}\"),",
            checker.stylist().indentation().as_str(),
            checker.slice(reduction.column.unwrap_or(first_column)),
            reduction.method
        )
        .ok()?;
    }
    write!(text, "{newline}{indentation})").ok()?;
    replacement(
        checker,
        TextRange::new(collected.start.start(), frame.end()),
        text,
    )
}

/// The value of `name = value` or `return value`.
fn returned_or_assigned(statement: &Stmt) -> Option<&Expr> {
    match statement {
        Stmt::Assign(assign) => Some(&assign.value),
        Stmt::AnnAssign(assign) => assign.value.as_deref(),
        Stmt::Return(statement) => statement.value.as_deref(),
        _ => None,
    }
}

/// The text labels in `pd.DataFrame(rows, columns=["a", "b"])`.
fn column_labels<'a>(
    checker: &Checker<'_>,
    frame: &'a ExprCall,
    rows: &str,
) -> Option<Vec<&'a ExprStringLiteral>> {
    let ([data], [columns]) = (
        frame.arguments.args.as_ref(),
        frame.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    if !is_name(data, rows)
        || columns.arg.as_deref() != Some("columns")
        || !is_pandas_function(checker, &frame.func, "DataFrame")
    {
        return None;
    }
    columns
        .value
        .as_list_expr()?
        .elts
        .iter()
        .map(Expr::as_string_literal_expr)
        .collect()
}

/// Returns `true` if every option of `groupby` means the same for a loop and for `agg`.
fn keeps_groups(keys: &Arguments) -> bool {
    keys.keywords
        .iter()
        .all(|keyword| matches!(keyword.arg.as_deref(), Some("sort" | "observed" | "dropna")))
}

/// One value of a row: `part["price"].median()`, also inside `float(...)`, or `len(part)`.
struct Reduction<'a> {
    /// `None` for the number of rows, which every column gives.
    column: Option<&'a ExprStringLiteral>,
    method: &'a str,
}

impl<'a> Reduction<'a> {
    fn from_expr(checker: &Checker<'_>, value: &'a Expr, part: &str) -> Option<Self> {
        let semantic = checker.semantic();
        let mut value = value;
        if let Expr::Call(call) = value
            && let ([argument], []) = (
                call.arguments.args.as_ref(),
                call.arguments.keywords.as_ref(),
            )
        {
            if semantic.match_builtin_expr(&call.func, "len") {
                return is_name(argument, part).then_some(Self {
                    column: None,
                    method: "size",
                });
            }
            if semantic.match_builtin_expr(&call.func, "float")
                || semantic.match_builtin_expr(&call.func, "int")
            {
                value = argument;
            }
        }
        let (column, method) = method_without_arguments(value)?;
        let (frame, label) = single_index(column)?;
        (is_reduction(method) && is_name(frame, part)).then_some(Self {
            column: Some(label.as_string_literal_expr()?),
            method,
        })
    }
}
