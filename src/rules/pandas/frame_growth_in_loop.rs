use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, Stmt, StmtAssign};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    binds_or_suspends, comprehension_clause, frame_before_loop, is_name, iterable_source, mentions,
    replacement, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/frame-growth-in-loop",
    name: "frame-growth-in-loop",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Collect rows in a list and build the frame once instead of adding rows in a loop.",
};

/// Check `out.loc[len(out)] = row` inside a loop.
pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) || !checker.in_loop() {
        return;
    }
    let Stmt::Assign(assign) = stmt else {
        return;
    };
    let [target] = assign.targets.as_slice() else {
        return;
    };
    let Some(grown) = grown_frame(checker, target) else {
        return;
    };
    let fix = frame_built_once(checker, stmt, assign, grown);
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        "Adding one row at a time copies the frame each time. Collect the rows in a list and build \
         the frame once, as in pd.DataFrame(rows, columns=cols).",
        fix,
    );
}

/// `out` in `out.loc[len(out)]`.
fn grown_frame<'a>(checker: &Checker<'a>, target: &'a Expr) -> Option<&'a Expr> {
    let (Expr::Attribute(loc), Expr::Call(length)) = single_index(target)? else {
        return None;
    };
    let ([measured], []) = (
        length.arguments.args.as_ref(),
        length.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    (loc.attr.as_str() == "loc"
        && ComparableExpr::from(measured) == ComparableExpr::from(&loc.value)
        && checker.semantic().match_builtin_expr(&length.func, "len"))
    .then_some(loc.value.as_ref())
}

/// Replace `out = pd.DataFrame(columns=names)` and a `for` loop that only adds rows to it.
fn frame_built_once(
    checker: &Checker<'_>,
    stmt: &Stmt,
    assign: &StmtAssign,
    grown: &Expr,
) -> Option<Fix> {
    let parent = checker.semantic().current_statement_parent()?;
    let Stmt::For(statement) = parent else {
        return None;
    };
    let row = assign.value.as_ref();
    let [only] = statement.body.as_slice() else {
        return None;
    };
    let is_loop_variable = matches!(
        statement.target.as_ref(),
        Expr::Name(target) if is_name(row, target.id.as_str())
    );
    // A row from a call can be one number for every column, which no list of rows can hold.
    if only.range() != stmt.range()
        || !(is_loop_variable || matches!(row, Expr::List(_) | Expr::Tuple(_) | Expr::Dict(_)))
        || mentions(row, grown)
        || mentions(&statement.iter, grown)
        || binds_or_suspends(row)
    {
        return None;
    }
    let (start, empty) = frame_before_loop(checker, parent, grown)?;
    let ([], [columns]) = (
        empty.arguments.args.as_ref(),
        empty.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    if columns.arg.as_deref() != Some("columns") {
        return None;
    }

    let clause = comprehension_clause(checker, statement)?;
    let rows = if is_loop_variable {
        iterable_source(checker, &statement.iter, statement.into())
    } else {
        format!("[{} {clause}]", iterable_source(checker, row, stmt.into()))
    };
    replacement(
        checker,
        TextRange::new(start.start(), parent.end()),
        format!(
            "{} = {}({rows}, {})",
            checker.slice(grown),
            checker.slice(empty.func.as_ref()),
            checker.slice(columns)
        ),
    )
}
