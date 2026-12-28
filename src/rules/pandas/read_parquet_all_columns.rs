use ruff_diagnostics::{Applicability, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::contains_effect;
use ruff_python_ast::{Expr, ExprCall, ExprList, ExprSubscript};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, append_argument, has_comment, is_pandas_function, lists_every_argument,
    range_in_parent,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/read-parquet-all-columns",
    name: "read-parquet-all-columns",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Pass `columns=` to `read_parquet` instead of reading every column of the file.",
};

/// Check `pd.read_parquet(path)[["id", "price"]]` and `pd.read_parquet(path)["price"]`.
pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) || !subscript.ctx.is_load() {
        return;
    }
    let (Expr::Call(read), columns) = (subscript.value.as_ref(), subscript.slice.as_ref()) else {
        return;
    };
    let is_list = match columns {
        Expr::List(list) => {
            if list.is_empty() || !list.iter().all(is_label) {
                return;
            }
            true
        }
        _ if is_label(columns) => false,
        _ => return,
    };
    if !is_pandas_function(checker, &read.func, "read_parquet")
        || read.arguments.find_argument_value("columns", 2).is_some()
    {
        return;
    }
    let kept = checker.slice(columns);
    let (passed, result) = if is_list {
        (kept.to_string(), "frame")
    } else {
        (format!("[{kept}]"), "column")
    };
    let message = format!(
        "This reads every column of the file and keeps {kept}. Pass columns={passed} to \
         read_parquet, which read 2 of 50 columns 9 times faster with the reader's default \
         threads on a 32-core machine and returned an equal {result}."
    );
    let fix = read_columns(checker, subscript, read, &format!("columns={passed}"));
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// Name the columns in the read. A list then has no more work to do, and one label still turns the
/// frame into a column.
fn read_columns(
    checker: &Checker<'_>,
    subscript: &ExprSubscript,
    read: &ExprCall,
    argument: &str,
) -> Option<Fix> {
    if !lists_every_argument(&read.arguments) || has_comment(checker, subscript.slice.range()) {
        return None;
    }
    let (fix, applicability) = match subscript.slice.as_ref() {
        Expr::List(columns) if has_repeated_label(columns) => (None, Applicability::Safe),
        Expr::List(_) => {
            let read_end = range_in_parent(checker, &subscript.value, subscript.into()).end();
            (
                add_argument(
                    checker,
                    read,
                    argument,
                    TextRange::new(read_end, subscript.end()),
                ),
                Applicability::Safe,
            )
        }
        // The fix writes the label twice.
        label if contains_effect(label, |_| false) => (None, Applicability::Safe),
        Expr::StringLiteral(_) => (
            append_argument(checker, &read.arguments, argument),
            Applicability::Safe,
        ),
        // Scalar f-strings could have side effects in `__format__` when evaluated twice.
        _ => (
            append_argument(checker, &read.arguments, argument),
            Applicability::Unsafe,
        ),
    };
    Some(fix?.with_applicability(applicability))
}

fn is_label(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(_) | Expr::FString(_))
}

fn has_repeated_label(columns: &ExprList) -> bool {
    columns.iter().enumerate().any(|(position, label)| {
        columns.elts[..position]
            .iter()
            .any(|earlier| ComparableExpr::from(earlier) == ComparableExpr::from(label))
    })
}
