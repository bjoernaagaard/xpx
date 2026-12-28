use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, ExprListComp, ExprSlice, Int, Number, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    binds_or_suspends, is_name, is_pandas_function, is_value_comparison, iterable_source,
    mentions_name, range_in_parent, replacement, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/filter-before-frame",
    name: "filter-before-frame",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Build a frame from all records and select rows with a mask on the column.",
};

/// Check `pd.DataFrame([row for row in rows if row[0] == "D"])`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(Expr::ListComp(records)) = call.arguments.args.first() else {
        return;
    };
    if records
        .generators
        .iter()
        .all(|clause| clause.ifs.is_empty())
        || !is_pandas_function(checker, &call.func, "DataFrame")
    {
        return;
    }
    let fix = mask_after_frame(checker, call, records);
    checker.report_full(
        &RULE,
        RULE.severity,
        records.range(),
        "This tests every record in Python before the frame is built. Build the frame from all \
         records, and select the rows with a mask on the column.",
        fix,
    );
}

/// Write `frame = pd.DataFrame(rows)` and `frame = frame[frame[0] == "D"]`.
///
/// This needs one test of one field, and records that go into the frame whole or without their
/// first field.
fn mask_after_frame(checker: &Checker<'_>, call: &ExprCall, records: &ExprListComp) -> Option<Fix> {
    let statement = checker.semantic().current_statement();
    let Stmt::Assign(assign) = statement else {
        return None;
    };
    let ([Expr::Name(frame)], [clause]) =
        (assign.targets.as_slice(), records.generators.as_slice())
    else {
        return None;
    };
    let (Expr::Name(record), [Expr::Compare(test)]) = (&clause.target, clause.ifs.as_slice())
    else {
        return None;
    };
    let (frame, record) = (frame.id.as_str(), record.id.as_str());
    let (field, op, value) = test.as_single()?;
    let (tested, label) = single_index(field)?;
    if assign.value.range() != call.range()
        || clause.is_async
        || !is_name(tested, record)
        || !is_value_comparison(*op)
        || mentions_name(value, record)
        || mentions_name(value, frame)
        || binds_or_suspends(value)
        || binds_or_suspends(&clause.iter)
    {
        return None;
    }

    let columns = match call.arguments.keywords.as_ref() {
        [] => None,
        [columns] if columns.arg.as_deref() == Some("columns") => Some(&columns.value),
        _ => return None,
    };
    let is_position = is_integer_literal(label);
    let mut selection = String::new();
    match (records.elt.as_ref(), columns) {
        // The records can be dicts, which `columns=` would select from by name.
        (elt, None) if is_name(elt, record) => {
            if !is_position && !label.is_string_literal_expr() {
                return None;
            }
        }
        (elt, Some(_)) if is_name(elt, record) && is_position => {}
        // Without `columns=` the labels would start at 1.
        (elt, Some(_)) if is_position && is_without_first(elt, record) => {
            selection.push_str(".drop(columns=0)");
        }
        _ => return None,
    }
    if call.arguments.args.len() != 1 || columns.is_some_and(|names| mentions_name(names, frame)) {
        return None;
    }
    if let Some(names) = columns {
        selection.push_str(".set_axis(");
        selection.push_str(checker.slice(names));
        selection.push_str(", axis=1)");
    }
    let indentation = indentation_at_offset(statement.start(), checker.source())?;
    replacement(
        checker,
        statement.range(),
        format!(
            "{frame} = {function}({rows}){newline}{indentation}{frame} = \
             {frame}[{frame}[{label}] {op} {value}]{selection}",
            function = checker.slice(call.func.as_ref()),
            rows = iterable_source(checker, &clause.iter, clause.into()),
            newline = checker.stylist().line_ending().as_str(),
            label = checker.slice(label),
            op = op.as_str(),
            value = checker.slice(range_in_parent(checker, value, test.into())),
        ),
    )
}

fn is_integer_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if matches!(number.value, Number::Int(_)))
}

/// Returns `true` for `record[1:]`.
fn is_without_first(expr: &Expr, record: &str) -> bool {
    let Some((
        value,
        Expr::Slice(ExprSlice {
            lower, upper, step, ..
        }),
    )) = single_index(expr)
    else {
        return false;
    };
    is_name(value, record)
        && upper.is_none()
        && step.is_none()
        && matches!(
            lower.as_deref(),
            Some(Expr::NumberLiteral(number))
                if matches!(&number.value, Number::Int(first) if *first == Int::ONE)
        )
}
