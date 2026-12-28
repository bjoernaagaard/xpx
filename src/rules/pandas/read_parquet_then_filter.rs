use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{CmpOp, Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, enclosing_suite, is_integer_literal, is_pandas_function, is_value_comparison,
    lists_every_argument, mentions, method_call, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/read-parquet-then-filter",
    name: "read-parquet-then-filter",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass a row test to `read_parquet` instead of reading every row of the file.",
};

/// Check `df = df[df["id"] >= 900_000]` right after `df = pd.read_parquet(path)`.
pub fn check<'a>(checker: &mut Checker<'a>, statement: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(filter) = RowFilter::from_statement(statement) else {
        return;
    };
    let semantic = checker.semantic();
    let Some((previous, read)) = semantic
        .current_statement_id()
        .and_then(|id| enclosing_suite(checker, statement, id))
        .and_then(|suite| suite.previous_sibling())
        .and_then(|previous| Some((previous, read_into(checker, previous, filter.frame)?)))
    else {
        return;
    };

    let column = checker.slice(filter.column);
    let start = format!(
        "This reads every row of the file and then keeps the rows where {column} passes the test. \
         Pass the test to read_parquet"
    );
    let end = "The rows come back numbered from 0 when the file stores no index, where the mask \
               kept their old labels.";
    let (message, fix) = if is_plain_read(read) && filter.has_integer_lower_bound() {
        let rest = TextRange::new(previous.end(), statement.end());
        (
            format!("{start} so PyArrow can skip row groups. {end}"),
            pass_filter(checker, read, &filter, rest),
        )
    } else {
        (
            format!(
                "{start}, as in filters=[(\"id\", \">=\", 900000)], which skips the row groups \
                 that hold no such row. It read the last tenth of a file with 10 row groups 5 \
                 times faster with the reader's default threads on a 32-core machine. {end}"
            ),
            None,
        )
    };
    checker.report_full(&RULE, RULE.severity, statement.range(), message, fix);
}

/// `frame = frame[frame["column"] >= value]`.
struct RowFilter<'a> {
    frame: &'a Expr,
    column: &'a Expr,
    /// `None` for `isin`.
    op: Option<CmpOp>,
    value: &'a Expr,
}

impl<'a> RowFilter<'a> {
    fn from_statement(statement: &'a Stmt) -> Option<Self> {
        let Stmt::Assign(assign) = statement else {
            return None;
        };
        let [frame] = assign.targets.as_slice() else {
            return None;
        };
        let (filtered, mask) = single_index(&assign.value)?;
        let (tested, op, value) = match mask {
            Expr::Compare(compare) => {
                let (tested, op, value) = compare.as_single()?;
                (
                    tested,
                    is_value_comparison(*op).then_some(Some(*op))?,
                    value,
                )
            }
            Expr::Call(_) => {
                let (isin, arguments) = method_call(mask)?;
                let ("isin", [values], []) = (
                    isin.attr.as_str(),
                    arguments.args.as_ref(),
                    arguments.keywords.as_ref(),
                ) else {
                    return None;
                };
                (isin.value.as_ref(), None, values)
            }
            _ => return None,
        };
        let (source, column) = single_index(tested)?;
        // The spec also accepts `df[df["a"] > df["b"]]`, but `filters=` takes no other column.
        (is_same(filtered, frame)
            && is_same(source, frame)
            && matches!(column, Expr::StringLiteral(_) | Expr::FString(_))
            && !mentions(column, filtered)
            && !mentions(value, filtered))
        .then_some(Self {
            frame,
            column,
            op,
            value,
        })
    }

    fn has_integer_lower_bound(&self) -> bool {
        self.op == Some(CmpOp::GtE) && is_integer_literal(self.value)
    }
}

fn is_same(left: &Expr, right: &Expr) -> bool {
    ComparableExpr::from(left) == ComparableExpr::from(right)
}

/// The call in `frame = pd.read_parquet(...)` without `filters=`.
fn read_into<'a>(checker: &Checker<'a>, statement: &'a Stmt, frame: &Expr) -> Option<&'a ExprCall> {
    let Stmt::Assign(assign) = statement else {
        return None;
    };
    let ([target], Expr::Call(read)) = (assign.targets.as_slice(), assign.value.as_ref()) else {
        return None;
    };
    (is_same(target, frame)
        && read.arguments.find_keyword("filters").is_none()
        && is_pandas_function(checker, &read.func, "read_parquet"))
    .then_some(read)
}

/// Returns `true` for a read that gets a path and nothing else.
fn is_plain_read(read: &ExprCall) -> bool {
    read.arguments.len() == 1
        && lists_every_argument(&read.arguments)
        && read.arguments.find_argument_value("path", 0).is_some()
}

fn pass_filter(
    checker: &Checker<'_>,
    read: &ExprCall,
    filter: &RowFilter<'_>,
    rest: TextRange,
) -> Option<Fix> {
    let argument = format!(
        "engine=\"pyarrow\", filters=[({}, \">=\", {})]",
        checker.slice(filter.column),
        checker.slice(filter.value)
    );
    add_argument(checker, read, &argument, rest)
}
