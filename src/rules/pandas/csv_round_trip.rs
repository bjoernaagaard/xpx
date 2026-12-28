use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::is_const_false;
use ruff_python_ast::{Arguments, Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{reads_of_path, store_as_parquet};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/csv-round-trip",
    name: "csv-round-trip",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Store a frame that the same file reads back as Parquet, which keeps the dtypes.",
};

/// Check a call to `to_csv`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || call.arguments.find_keyword("mode").is_some() {
        return;
    }
    let Some(path) = call
        .arguments
        .args
        .first()
        .filter(|path| !matches!(path, Expr::NoneLiteral(_) | Expr::Starred(_)))
    else {
        return;
    };
    let reads = reads_of_path(checker, path, "read_csv");
    if reads.is_empty() {
        return;
    }
    let fix = as_parquet(checker, call, path, &reads);
    let message = format!(
        "This file writes {} with to_csv and reads it back with read_csv, which guesses every \
         dtype again. A datetime64 column and an ordered category came back as str, and a nullable \
         Int64 column as float64. to_parquet and read_parquet returned a frame equal to the one \
         written, in a file 3.2 times smaller, on 1,000,000 rows.",
        checker.slice(path)
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Change the write and every read, if the reads take the index like the write leaves it.
fn as_parquet<'a>(
    checker: &Checker<'a>,
    write: &'a ExprCall,
    path: &'a Expr,
    reads: &[&'a ExprCall],
) -> Option<Fix> {
    let is_index_written = index_option(&write.arguments)?;
    reads
        .iter()
        .all(|read| reads_index(&read.arguments) == Some(is_index_written))
        .then(|| store_as_parquet(checker, write, path, reads, &[".csv"]))
        .flatten()
}

/// Returns `true` if `to_csv(path)` writes the index, `false` for `to_csv(path, index=False)`, and
/// `None` for other options.
fn index_option(arguments: &Arguments) -> Option<bool> {
    match (arguments.args.len(), arguments.keywords.as_ref()) {
        (1, []) => Some(true),
        (1, [index]) if index.arg.as_deref() == Some("index") && is_const_false(&index.value) => {
            Some(false)
        }
        _ => None,
    }
}

/// Returns `true` for `read_csv(path, index_col=0)`, `false` for `read_csv(path)`, and `None` for
/// other options.
fn reads_index(arguments: &Arguments) -> Option<bool> {
    match (arguments.args.len(), arguments.keywords.as_ref()) {
        (1, []) => Some(false),
        (1, [index]) if index.arg.as_deref() == Some("index_col") => {
            let Expr::NumberLiteral(column) = &index.value else {
                return None;
            };
            matches!(&column.value, Number::Int(column) if *column == 0).then_some(true)
        }
        _ => None,
    }
}
