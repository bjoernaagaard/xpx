use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Expr, ExprCall, ExprSubscript, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    enclosing_suite, has_comment, is_name, is_repeatable_receiver, isolated_module_member,
    mentions_name, method_call, qualified_in, range_in_parent, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/repeat-rows-by-index",
    name: "repeat-rows-by-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Repeat rows with a cross merge instead of `index.repeat`.",
};

/// Check `keys.loc[keys.index.repeat(n)]` and `keys.iloc[np.repeat(...)]`.
pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(indexer), Expr::Call(rows)) =
        (subscript.value.as_ref(), subscript.slice.as_ref())
    else {
        return;
    };
    let indexer_name = indexer.attr.as_str();
    if !matches!(indexer_name, "loc" | "iloc") {
        return;
    }
    let count = (indexer_name == "loc")
        .then(|| index_repeats(rows, &indexer.value))
        .flatten();
    if count.is_none() && !is_numpy_function(checker, &rows.func, "repeat") {
        return;
    }
    let frame = checker.slice(range_in_parent(checker, &indexer.value, indexer.into()));
    let message = format!(
        "This repeats every row of {frame} through its index. Use a cross merge, as in \
         {frame}.merge(positions, how=\"cross\") with positions = pd.DataFrame({{\"position\": \
         range(n)}}), which also adds the position and leaves no index to reset."
    );
    let fix = count.and_then(|count| cross_merge(checker, subscript, &indexer.value, count));
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// `n` in `frame.index.repeat(n)`.
fn index_repeats<'a>(rows: &'a ExprCall, frame: &Expr) -> Option<&'a Expr> {
    let index = rows.func.as_attribute_expr()?;
    let ("repeat", Expr::Attribute(source), [count], []) = (
        index.attr.as_str(),
        index.value.as_ref(),
        rows.arguments.args.as_ref(),
        rows.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    (source.attr.as_str() == "index" && is_same(&source.value, frame)).then_some(count)
}

fn is_same(left: &Expr, right: &Expr) -> bool {
    ComparableExpr::from(left) == ComparableExpr::from(right)
}

fn is_numpy_function<'a>(checker: &Checker<'a>, function: &'a Expr, name: &str) -> bool {
    qualified_in(checker, function, "numpy")
        .is_some_and(|found| matches!(found.segments(), ["numpy", member] if *member == name))
}

/// Replace `long = keys.loc[keys.index.repeat(n)].reset_index(drop=True)` and the statement
/// `long["position"] = np.tile(np.arange(n), len(keys))` after it.
///
/// Without the second statement no name exists for the column of positions.
fn cross_merge<'a>(
    checker: &Checker<'a>,
    subscript: &'a ExprSubscript,
    frame: &'a Expr,
    count: &'a Expr,
) -> Option<Fix> {
    const POSITIONS: &str = "positions";
    let semantic = checker.semantic();
    let statement = semantic.current_statement();
    let Stmt::Assign(assign) = statement else {
        return None;
    };
    let [Expr::Name(result)] = assign.targets.as_slice() else {
        return None;
    };
    let result = result.id.as_str();
    let (reset, options) = method_call(&assign.value)?;
    let ("reset_index", [], [drop]) = (
        reset.attr.as_str(),
        options.args.as_ref(),
        options.keywords.as_ref(),
    ) else {
        return None;
    };
    let next = enclosing_suite(checker, statement, semantic.current_statement_id()?)?
        .next_sibling()?
        .as_assign_stmt()?;
    let [position] = next.targets.as_slice() else {
        return None;
    };
    let (target, label) = single_index(position)?;
    let positions = tiled_positions(checker, &next.value, frame, count)?;
    if reset.value.range() != subscript.range()
        || drop.arg.as_deref() != Some("drop")
        || !is_const_true(&drop.value)
        || !is_name(target, result)
        || !label.is_string_literal_expr()
        || !is_repeatable_receiver(frame)
        || !is_repeatable_receiver(count)
        // `len(keys)` would count the rows of the new frame.
        || mentions_name(frame, result)
        || mentions_name(count, result)
        || !semantic.is_available(POSITIONS)
    {
        return None;
    }
    let range = TextRange::new(statement.start(), next.end());
    if has_comment(checker, range) {
        return None;
    }
    let (constructor, import) = isolated_module_member(checker, "pandas", "pd", "DataFrame")?;
    let text = format!(
        "{POSITIONS} = {constructor}({{{}: {}}}){}{}{result} = {}.merge({POSITIONS}, \
         how=\"cross\")",
        checker.slice(label),
        checker.slice(positions),
        checker.stylist().line_ending().as_str(),
        indentation_at_offset(statement.start(), checker.source())?,
        checker.slice(frame),
    );
    Some(
        Fix::unsafe_edits(Edit::range_replacement(text, range), import.edit)
            .isolate(import.isolation),
    )
}

/// `np.arange(n)` in `np.tile(np.arange(n), len(frame))`.
fn tiled_positions<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    frame: &Expr,
    count: &Expr,
) -> Option<&'a Expr> {
    let tile = expr.as_call_expr()?;
    let ([positions, Expr::Call(length)], []) = (
        tile.arguments.args.as_ref(),
        tile.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    let range = positions.as_call_expr()?;
    let is_wanted = is_numpy_function(checker, &tile.func, "tile")
        && is_numpy_function(checker, &range.func, "arange")
        && is_only_argument(range, count)
        && checker.semantic().match_builtin_expr(&length.func, "len")
        && is_only_argument(length, frame);
    is_wanted.then_some(positions)
}

fn is_only_argument(call: &ExprCall, wanted: &Expr) -> bool {
    call.arguments.keywords.is_empty()
        && matches!(call.arguments.args.as_ref(), [argument] if is_same(argument, wanted))
}
