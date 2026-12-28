use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    CmpOp, Expr, ExprBinOp, ExprCall, ExprCompare, ExprSubscript, Number, Operator,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    RowSelection, has_comment, is_repeatable, lists_every_argument, method_without_arguments,
    qualified_in, range_in_parent, replacement,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/index-time-mask",
    name: "index-time-mask",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Select a time of day with `at_time` or `between_time` instead of an index mask.",
};

/// Check `ts[ts.index.time == time(12)]` and `ts[(ts.index.hour >= 8) & (ts.index.hour < 16)]`.
pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    // `at_time` and `between_time` return new objects, which no assignment can write to.
    if !checker.is_rule_enabled(&RULE) || !subscript.ctx.is_load() {
        return;
    }
    let Some(selection) = RowSelection::from_subscript(subscript) else {
        return;
    };
    match selection.mask {
        Expr::Compare(test) => check_time(checker, subscript, selection, test),
        Expr::BinOp(masks) => check_hours(checker, subscript, selection, masks),
        _ => {}
    }
}

/// `ts.index.time == time(12)` -> `ts.at_time(time(12))`.
fn check_time<'a>(
    checker: &mut Checker<'a>,
    subscript: &'a ExprSubscript,
    selection: RowSelection<'a>,
    test: &'a ExprCompare,
) {
    let Some((tested, CmpOp::Eq, Expr::Call(time))) = test.as_single() else {
        return;
    };
    let is_constructor = is_time_constructor(checker, time);
    // `time.time()` is a number.
    let is_time_of_date = matches!(
        method_without_arguments(&test.operands[1]),
        Some((_, "time"))
    ) && !checker.resolves_unambiguously_to_module(&time.func, "time");
    if selection.index_part(tested) != Some("time") || !(is_constructor || is_time_of_date) {
        return;
    }
    let text = format!(
        "{}.at_time({})",
        selection.frame_source(checker),
        checker.slice(range_in_parent(checker, &test.operands[1], test.into()))
    );
    let message = format!("index.time builds a Python time object for every row. Write {text}.");
    let can_fix = (!is_constructor || is_without_zone(time))
        && is_repeatable(selection.frame)
        && !has_comment(checker, subscript.range());
    let fix = can_fix.then(|| {
        let edit = Edit::range_replacement(text, subscript.range());
        if is_constructor {
            Fix::safe_edit(edit)
        } else {
            Fix::unsafe_edit(edit)
        }
    });
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// Returns `true` for a call to `datetime.time`.
fn is_time_constructor<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    qualified_in(checker, &call.func, "datetime")
        .is_some_and(|name| matches!(name.segments(), [_, "time"]))
}

/// Returns `false` if the time can have a zone: `index.time` never equals such a time, and
/// `at_time` converts the index to the zone.
fn is_without_zone(time: &ExprCall) -> bool {
    lists_every_argument(&time.arguments) && time.arguments.find_argument("tzinfo", 4).is_none()
}

/// `(ts.index.hour >= 8) & (ts.index.hour < 16)` ->
/// `ts.between_time("8:00", "16:00", inclusive="left")`.
fn check_hours<'a>(
    checker: &mut Checker<'a>,
    subscript: &'a ExprSubscript,
    selection: RowSelection<'a>,
    masks: &'a ExprBinOp,
) {
    let (Some(first), Some(last)) = (
        hour_limit(selection, &masks.left, CmpOp::GtE),
        hour_limit(selection, &masks.right, CmpOp::Lt),
    ) else {
        return;
    };
    if masks.op != Operator::BitAnd || last == 0 {
        return;
    }
    let text = format!(
        "{}.between_time(\"{first}:00\", \"{last}:00\", inclusive=\"left\")",
        selection.frame_source(checker)
    );
    let message = format!("between_time selects a part of the day in one call. Write {text}.");
    // With `first >= last` the masks select nothing, and `between_time` goes across midnight.
    let fix = (first < last && is_repeatable(selection.frame))
        .then(|| replacement(checker, subscript.range(), text))
        .flatten();
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// The whole hour in `ts.index.hour >= 8`.
fn hour_limit(selection: RowSelection<'_>, mask: &Expr, wanted: CmpOp) -> Option<u8> {
    let Expr::Compare(test) = mask else {
        return None;
    };
    let (tested, op, Expr::NumberLiteral(hour)) = test.as_single()? else {
        return None;
    };
    let Number::Int(hour) = &hour.value else {
        return None;
    };
    (*op == wanted && selection.index_part(tested) == Some("hour"))
        .then(|| hour.as_u8())
        .flatten()
        .filter(|hour| *hour < 24)
}
