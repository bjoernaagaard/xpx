use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::has_comment_or_continuation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_value_comparison, lists_every_argument, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-eager-read-before-query",
    name: "polars-eager-read-before-query",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Start a selective lazy Polars query with a file scan instead of an eager read.",
};

const READERS: [(&str, &str); 4] = [
    ("read_parquet", "scan_parquet"),
    ("read_csv", "scan_csv"),
    ("read_ipc", "scan_ipc"),
    ("read_ndjson", "scan_ndjson"),
];

pub fn check(checker: &mut Checker<'_>, query: &ExprAttribute, args: &Arguments) {
    let Some((lazy, lazy_args)) = method_call(&query.value) else {
        return;
    };
    let Expr::Call(read) = lazy.value.as_ref() else {
        return;
    };
    let read_args = &read.arguments;
    if lazy.attr.as_str() != "lazy" || !lazy_args.is_empty() || read_args.len() != 1 {
        return;
    }
    let Some(source @ (Expr::StringLiteral(_) | Expr::Name(_))) =
        read_args.find_argument_value("source", 0)
    else {
        return;
    };
    if !lists_every_argument(read_args) || !args.keywords.is_empty() {
        return;
    }
    let Some((_, scanner)) = READERS
        .into_iter()
        .find(|&(reader, _)| super::is_polars(checker, &read.func, reader))
    else {
        return;
    };
    let selective = match query.attr.as_str() {
        "select" => !args.args.is_empty() && args.args.iter().all(is_column_name),
        "filter" => matches!(&*args.args, [predicate] if is_column_comparison(checker, predicate)),
        _ => false,
    };
    if !selective {
        return;
    }

    let range = query.value.range();
    let fix = scan_fix(checker, read, source, range, scanner);
    checker.report_fact(
        &RULE,
        range,
        format!("This eager read runs before the filter or projection. Consider `{scanner}` if the file can be read at collection time."),
        fix,
        Evidence::note(read.func.range(), "This Polars reader loads the file eagerly."),
    );
}

fn is_column_name(expr: &Expr) -> bool {
    let Expr::StringLiteral(literal) = expr else {
        return false;
    };
    let name = literal.value.to_str();
    !(name.is_empty() || name == "*" || (name.starts_with('^') && name.ends_with('$')))
}

fn is_column_comparison(checker: &Checker<'_>, predicate: &Expr) -> bool {
    let Expr::Compare(compare) = predicate else {
        return false;
    };
    let ([op], [left, right]) = (compare.ops.as_ref(), compare.operands.as_ref()) else {
        return false;
    };
    if !is_value_comparison(*op)
        || !matches!(
            right,
            Expr::NumberLiteral(_) | Expr::BooleanLiteral(_) | Expr::StringLiteral(_)
        )
    {
        return false;
    }
    let is_polars_column = |expr: &Expr| {
        matches!(expr, Expr::Call(call)
            if call.arguments.keywords.is_empty()
                && matches!(&*call.arguments.args, [name] if is_column_name(name))
                && super::is_polars(checker, &call.func, "col"))
    };
    is_polars_column(left) || checker.all_assignments_match(left, is_polars_column)
}

fn scan_fix(
    checker: &Checker<'_>,
    read: &ExprCall,
    source: &Expr,
    range: TextRange,
    scanner: &str,
) -> Option<Fix> {
    let Expr::Attribute(reader) = read.func.as_ref() else {
        return None;
    };
    let Expr::Name(module) = reader.value.as_ref() else {
        return None;
    };
    if !matches!(source, Expr::StringLiteral(path) if !path.value.is_empty())
        || !read.arguments.keywords.is_empty()
        || range.start() != read.start()
        || read.start() != module.start()
        || has_comment_or_continuation(checker, range)
    {
        return None;
    }
    let module = checker.slice(module.range());
    let arguments = checker.slice(read.arguments.range());
    Some(Fix::unsafe_edit(Edit::range_replacement(
        format!("{module}.{scanner}{arguments}"),
        range,
    )))
}
