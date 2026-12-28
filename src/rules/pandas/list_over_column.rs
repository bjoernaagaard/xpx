use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprListComp, StmtFor};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    has_name_word, is_dict_name, is_name, is_test_path, method_call, method_without_arguments,
    range_in_parent, replacement, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/list-over-column",
    name: "list-over-column",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute on a whole column instead of building a list from it value by value.",
};

/// Check `[v.upper() for v in df["s"]]`.
pub fn check_comprehension<'a>(checker: &mut Checker<'a>, list: &'a ExprListComp) {
    if !checker.is_rule_enabled(&RULE)
        || !list
            .generators
            .iter()
            .any(|clause| is_frame_column(checker, &clause.iter))
        || is_test_path(checker.path())
    {
        return;
    }
    let fix = text_method(checker, list).and_then(|text| replacement(checker, list.range(), text));
    checker.report_full(
        &RULE,
        RULE.severity,
        list.range(),
        "A list comprehension over a column runs Python once per value. Use a column method such \
         as .str.upper() instead.",
        fix,
    );
}

/// Check a `for` statement over a column that appends to a list.
pub fn check_loop<'a>(checker: &mut Checker<'a>, statement: &'a StmtFor) {
    if !checker.is_rule_enabled(&RULE)
        || !is_frame_column(checker, looped_column(checker, &statement.iter))
        || !any_over_body(&statement.body, |expr| {
            method_call(expr).is_some_and(|(attr, _)| attr.attr.as_str() == "append")
        })
        || is_test_path(checker.path())
    {
        return;
    }
    checker.report(
        &RULE,
        statement.range(),
        "This loop appends one value per row in Python. Compute on the whole column and call \
         tolist() at the end.",
    );
}

/// `column` in `column`, `column.items()` and `enumerate(column)`.
fn looped_column<'a>(checker: &Checker<'_>, iterable: &'a Expr) -> &'a Expr {
    if let Some((column, "items")) = method_without_arguments(iterable) {
        return column;
    }
    match iterable {
        Expr::Call(call)
            if checker
                .semantic()
                .match_builtin_expr(&call.func, "enumerate") =>
        {
            match (
                call.arguments.args.as_ref(),
                call.arguments.keywords.as_ref(),
            ) {
                ([column], []) => column,
                _ => iterable,
            }
        }
        _ => iterable,
    }
}

/// Returns `true` for `df["a"]`. A value with another name is more often a list inside a dict.
fn is_frame_column(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(
        single_index(expr),
        Some((frame, Expr::StringLiteral(_) | Expr::FString(_)))
            if has_name_word(frame, &["df", "frame"]) && !is_dict_name(checker, frame)
    )
}

/// `[v.upper() for v in df["s"]]` -> `df["s"].str.upper().tolist()`.
fn text_method(checker: &Checker<'_>, list: &ExprListComp) -> Option<String> {
    let [clause] = list.generators.as_slice() else {
        return None;
    };
    let (value, method) = method_without_arguments(&list.elt)?;
    let is_plain = !clause.is_async
        && clause.ifs.is_empty()
        && is_name(value, clause.target.as_name_expr()?.id.as_str());
    (is_plain && is_text_method(method)).then(|| {
        let column = checker.slice(range_in_parent(checker, &clause.iter, clause.into()));
        format!("{column}.str.{method}().tolist()")
    })
}

/// Returns `true` for a method without arguments that `str` and `Series.str` share.
fn is_text_method(method: &str) -> bool {
    matches!(
        method,
        "upper"
            | "lower"
            | "strip"
            | "lstrip"
            | "rstrip"
            | "title"
            | "capitalize"
            | "swapcase"
            | "casefold"
            | "isdigit"
            | "isalpha"
            | "isalnum"
            | "isspace"
            | "islower"
            | "isupper"
            | "istitle"
    )
}
