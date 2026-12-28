use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_name, is_pandas_function, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/chunked-csv-concat",
    name: "chunked-csv-concat",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Read a CSV once instead of joining all of its chunks again.",
};

/// Check a call to `pd.concat`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(reader) = call
        .arguments
        .args
        .first()
        .and_then(|chunks| chunk_reader(checker, chunks))
    else {
        return;
    };
    let fix = whole_read(checker, call, reader);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "This reads the file in chunks and joins every chunk, so the whole file is in memory \
         anyway. With the reader's default threads on a 32-core machine it took 3 times as long as \
         one read_csv without chunksize, which returned an equal frame, and on one thread it took \
         as long. Drop chunksize, or reduce each chunk before the concat. To read only some columns \
         or rows, store the data as Parquet and pass columns= or filters= to read_parquet.",
        fix,
    );
}

/// The `pd.read_csv(path, chunksize=n)` in the call itself, `list(...)` around it, or
/// `[chunk for chunk in ...]`.
fn chunk_reader<'a>(checker: &Checker<'a>, chunks: &'a Expr) -> Option<&'a ExprCall> {
    let reader = match chunks {
        Expr::ListComp(comprehension) => {
            let ([generator], Expr::Name(chunk)) = (
                comprehension.generators.as_slice(),
                comprehension.elt.as_ref(),
            ) else {
                return None;
            };
            (generator.ifs.is_empty() && is_name(&generator.target, chunk.id.as_str()))
                .then_some(&generator.iter)?
        }
        Expr::Call(call) if checker.semantic().match_builtin_expr(&call.func, "list") => {
            let ([reader], []) = (
                call.arguments.args.as_ref(),
                call.arguments.keywords.as_ref(),
            ) else {
                return None;
            };
            reader
        }
        _ => chunks,
    };
    let Expr::Call(reader) = reader else {
        return None;
    };
    (is_pandas_function(checker, &reader.func, "read_csv")
        && reader.arguments.find_keyword("chunksize").is_some())
    .then_some(reader)
}

/// The read without `chunksize`, unless the concat does more than join the chunks.
fn whole_read(checker: &Checker<'_>, concat: &ExprCall, reader: &ExprCall) -> Option<Fix> {
    let joins_only = concat.arguments.args.len() == 1
        && match concat.arguments.keywords.as_ref() {
            [] => true,
            [keyword] => {
                keyword.arg.as_deref() == Some("ignore_index") && is_const_true(&keyword.value)
            }
            _ => false,
        };
    if !joins_only {
        return None;
    }
    let arguments: Vec<&str> = reader
        .arguments
        .iter_source_order()
        .filter(|argument| {
            !argument
                .as_keyword()
                .and_then(|keyword| keyword.arg.as_deref())
                .is_some_and(|name| matches!(name, "chunksize" | "iterator"))
        })
        .map(|argument| checker.slice(argument.range()))
        .collect();
    replacement(
        checker,
        concat.range(),
        format!(
            "{}({})",
            checker.slice(reader.func.as_ref()),
            arguments.join(", ")
        ),
    )
}
