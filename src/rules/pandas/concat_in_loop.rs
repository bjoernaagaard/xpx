use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, Stmt, traversal};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    binds_or_suspends, comprehension_clause, has_column_axis, is_pandas_function, method_call,
    replacement,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/concat-in-loop",
    name: "concat-in-loop",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Collect frames in a list and concat once instead of growing a frame in a loop.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) || !checker.in_loop() {
        return;
    }
    let (grown, value) = match stmt {
        // In `a = b = pd.concat(...)`, the last target is next to the call.
        Stmt::Assign(assign) => match assign.targets.last() {
            Some(target) => (target, assign.value.as_ref()),
            None => return,
        },
        Stmt::AnnAssign(assign) => match assign.value.as_deref() {
            Some(value) => (assign.target.as_ref(), value),
            None => return,
        },
        _ => return,
    };
    if !matches!(grown, Expr::Name(_) | Expr::Attribute(_)) {
        return;
    }
    let Some(concat) = concat_call(checker, value) else {
        return;
    };
    // On pandas 3 a concat of columns shares the columns that the frame already has.
    if has_column_axis(&concat.arguments)
        || !concat
            .arguments
            .iter_source_order()
            .any(|argument| mentions(argument.value(), grown))
    {
        return;
    }

    let is_whole_value = value.range() == concat.range();
    let fix = is_whole_value
        .then(|| concat_once(checker, stmt, grown, concat))
        .flatten();
    let message = format!(
        "{} grows by one concat per pass, and each concat copies every earlier row. Collect the \
         frames in a list and concat once after the loop.",
        checker.slice(grown)
    );
    checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
}

/// `pd.concat(...)`, also with one method call after it.
fn concat_call<'a>(checker: &Checker<'a>, value: &'a Expr) -> Option<&'a ExprCall> {
    let call = value.as_call_expr()?;
    if is_pandas_function(checker, &call.func, "concat") {
        return Some(call);
    }
    let (attr, _) = method_call(value)?;
    let inner = attr.value.as_call_expr()?;
    is_pandas_function(checker, &inner.func, "concat").then_some(inner)
}

fn mentions(expr: &Expr, wanted: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        ComparableExpr::from(inner) == ComparableExpr::from(wanted)
    })
}

/// Replace a `for` loop that only runs `out = pd.concat([out, part])`.
///
/// After `out = pd.DataFrame()` the parts are the whole result. Any other start stays in the
/// concat, as in `out = pd.concat([out, *[part for ...]])`.
fn concat_once(checker: &Checker<'_>, stmt: &Stmt, grown: &Expr, concat: &ExprCall) -> Option<Fix> {
    let parent = checker.semantic().current_statement_parent()?;
    let Stmt::For(statement) = parent else {
        return None;
    };
    let ([only], Stmt::Assign(assign), [Expr::List(list)]) = (
        statement.body.as_slice(),
        stmt,
        concat.arguments.args.as_ref(),
    ) else {
        return None;
    };
    let [start, part] = list.elts.as_slice() else {
        return None;
    };
    if only.range() != stmt.range()
        || assign.targets.len() != 1
        || ComparableExpr::from(start) != ComparableExpr::from(grown)
        || mentions(part, grown)
        || mentions(&statement.iter, grown)
        || part.is_starred_expr()
        || binds_or_suspends(part)
    {
        return None;
    }
    let mut options = String::new();
    for keyword in &concat.arguments.keywords {
        // Options such as `keys` describe each frame of the list.
        if !matches!(
            keyword.arg.as_deref()?,
            "ignore_index" | "sort" | "join" | "copy"
        ) {
            return None;
        }
        options.push_str(", ");
        options.push_str(checker.slice(keyword));
    }

    let parts = format!(
        "[{} {}]",
        checker.slice(part),
        comprehension_clause(checker, statement)?
    );
    let grown_source = checker.slice(grown);
    let function = checker.slice(concat.func.as_ref());
    if let Some(empty) = empty_start(checker, parent, grown)
        && checker.semantic().is_available("frames")
        && let Some(indentation) = indentation_at_offset(empty.start(), checker.source())
    {
        return replacement(
            checker,
            TextRange::new(empty.start(), parent.end()),
            format!(
                "frames = {parts}{newline}{indentation}{grown_source} = {function}(frames{options})",
                newline = checker.stylist().line_ending().as_str()
            ),
        );
    }
    replacement(
        checker,
        parent.range(),
        format!("{grown_source} = {function}([{grown_source}, *{parts}]{options})"),
    )
}

/// The statement `out = pd.DataFrame()` right before the loop.
fn empty_start<'a>(checker: &Checker<'a>, statement: &'a Stmt, grown: &Expr) -> Option<&'a Stmt> {
    let semantic = checker.semantic();
    let loop_id = semantic.current_statement_parent_id()?;
    let suite = match semantic.parent_statement(loop_id) {
        Some(parent) => traversal::suite(statement, parent)?,
        None => traversal::EnclosingSuite::new(checker.module_body(), statement.into())?,
    };
    let previous = suite.previous_sibling()?;
    let Stmt::Assign(assign) = previous else {
        return None;
    };
    let ([target], Expr::Call(call)) = (assign.targets.as_slice(), assign.value.as_ref()) else {
        return None;
    };
    (ComparableExpr::from(target) == ComparableExpr::from(grown)
        && call.arguments.is_empty()
        && is_pandas_function(checker, &call.func, "DataFrame"))
    .then_some(previous)
}
