use std::fmt::Write as _;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, is_pandas_function, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/read-csv-converters",
    name: "read-csv-converters",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `dtype` or change the column after the read instead of a function per value.",
};

/// Check `pd.read_csv(path, converters={"price": float})`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(converters) = call.arguments.find_keyword("converters") else {
        return;
    };
    if !is_pandas_function(checker, &call.func, "read_csv")
        && !is_pandas_function(checker, &call.func, "read_table")
    {
        return;
    }
    let fix = without_converters(checker, call, converters);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "converters calls a Python function once per value. Pass dtype for a type, or change the \
         column after reading, as in df[\"s\"].str.strip().",
        fix,
    );
}

/// Pass each type with `dtype=`, and call each `str` method on the column in a statement after
/// the read.
fn without_converters(checker: &Checker<'_>, call: &ExprCall, converters: &Keyword) -> Option<Fix> {
    let arguments = &call.arguments;
    let Expr::Dict(functions) = &converters.value else {
        return None;
    };
    if !lists_every_argument(arguments) || has_comment(checker, converters.range()) {
        return None;
    }
    let mut types = Vec::new();
    let mut methods = Vec::new();
    for item in functions {
        let label = checker.slice(
            item.key
                .as_ref()
                .filter(|key| key.is_string_literal_expr())?,
        );
        if is_type(checker, &item.value) {
            types.push(format!("{label}: {}", checker.slice(&item.value)));
        } else {
            methods.push((label, text_method(checker, &item.value)?));
        }
    }

    let edit = if types.is_empty() {
        remove_keyword_argument(arguments, converters, checker.tokens(), checker.source())?
    } else if arguments.find_keyword("dtype").is_none() {
        Edit::range_replacement(
            format!("dtype={{{}}}", types.join(", ")),
            converters.range(),
        )
    } else {
        return None;
    };
    if methods.is_empty() {
        return Some(Fix::unsafe_edit(edit));
    }
    Some(Fix::unsafe_edits(
        edit,
        [change_after_read(checker, call, &methods)?],
    ))
}

/// Returns `true` for a type that parses a text like the reader does. `bool("False")` is `True`.
fn is_type(checker: &Checker<'_>, function: &Expr) -> bool {
    ["float", "int", "str"]
        .iter()
        .any(|name| checker.semantic().match_builtin_expr(function, name))
}

/// `strip` in `str.strip`.
fn text_method<'a>(checker: &Checker<'_>, function: &'a Expr) -> Option<&'a str> {
    let attr = function.as_attribute_expr()?;
    let method = attr.attr.as_str();
    (checker.semantic().match_builtin_expr(&attr.value, "str")
        && matches!(
            method,
            "strip"
                | "lstrip"
                | "rstrip"
                | "lower"
                | "upper"
                | "title"
                | "capitalize"
                | "swapcase"
                | "casefold"
        ))
    .then_some(method)
}

/// Insert `df["name"] = df["name"].str.strip()` after `df = pd.read_csv(...)`.
fn change_after_read(
    checker: &Checker<'_>,
    call: &ExprCall,
    methods: &[(&str, &str)],
) -> Option<Edit> {
    let statement = checker.semantic().current_statement();
    let Stmt::Assign(assign) = statement else {
        return None;
    };
    let [Expr::Name(frame)] = assign.targets.as_slice() else {
        return None;
    };
    // With these options the result is a reader and not a frame.
    let is_reader = ["chunksize", "iterator"]
        .iter()
        .any(|name| call.arguments.find_keyword(name).is_some());
    let source = checker.source();
    if is_reader
        || assign.value.range() != call.range()
        || checker.indexer().in_multi_statement_line(statement, source)
    {
        return None;
    }
    let indentation = indentation_at_offset(statement.start(), source)?;
    let line_ending = checker.stylist().line_ending().as_str();
    let frame = frame.id.as_str();
    let mut statements = String::new();
    for (label, method) in methods {
        write!(
            statements,
            "{line_ending}{indentation}{frame}[{label}] = {frame}[{label}].str.{method}()"
        )
        .ok()?;
    }
    Some(Edit::insertion(
        statements,
        source.line_end(statement.end()),
    ))
}
