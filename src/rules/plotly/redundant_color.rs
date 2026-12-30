use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Keyword};
use ruff_text_size::Ranged;

use super::{PlotlyCall, mapping_value, same};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/redundant-color",
    name: "redundant-color",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop a color that repeats the x or y of the same chart.",
};

/// Check a call whose color repeats a coordinate.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    match target {
        PlotlyCall::Express(
            "area" | "bar" | "box" | "density_contour" | "ecdf" | "funnel" | "histogram" | "line"
            | "line_3d" | "scatter" | "scatter_3d" | "strip" | "violin",
        ) => check_express(checker, call),
        PlotlyCall::GraphObjects("Bar") => check_bar(checker, call),
        _ => {}
    }
}

fn check_express(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(color) = call
        .arguments
        .find_keyword("color")
        .filter(|color| color.value.is_string_literal_expr() || color.value.is_f_string_expr())
    else {
        return;
    };
    let Some(axis) = repeated_axis(call, &color.value) else {
        return;
    };
    let message = format!(
        "color={} repeats the column that {axis} already shows, so the chart encodes one variable \
         twice and adds a legend or a colorbar for it. With x=\"day\" and color=\"day\" the legend \
         held the same four names as the axis. Tufte asks to erase redundant data-ink. Drop color, \
         or use it for another variable.",
        checker.slice(&color.value)
    );
    let fix = drop_keyword(checker, call, color);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn check_bar(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    if has_keyword_unpacking(arguments) {
        return;
    }
    let repeated = |color: &Expr| {
        // One written color, such as "gray", is not data.
        if color.is_literal_expr() || color.is_f_string_expr() {
            return None;
        }
        repeated_axis(call, color)
    };
    let direct = arguments
        .find_keyword("marker_color")
        .and_then(|keyword| Some((&keyword.value, repeated(&keyword.value)?, Some(keyword))));
    let Some((color, axis, keyword)) = direct.or_else(|| {
        let marker = arguments.find_keyword("marker")?;
        let color = mapping_value(checker, &marker.value, "color")?;
        Some((color, repeated(color)?, None))
    }) else {
        return;
    };
    let message = format!(
        "The marker color {} repeats the values or categories used for coordinate {axis}. Color \
         can repeat a bar length or a category position. Tufte asks to erase redundant data-ink \
         within reason. Use one color unless the category colors serve another purpose, such as \
         matching another chart.",
        checker.slice(color)
    );
    // The spec gives no fix for a call with comments.
    let has_comment = checker
        .indexer()
        .comment_ranges()
        .intersects(arguments.range());
    let fix = keyword
        .filter(|_| !has_comment)
        .and_then(|keyword| drop_keyword(checker, call, keyword));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// The first of `x` and `y` in the call that is the same expression as `color`.
fn repeated_axis<'e>(call: &'e ExprCall, color: &Expr) -> Option<&'e str> {
    call.arguments.keywords.iter().find_map(|keyword| {
        keyword
            .arg
            .as_deref()
            .filter(|name| matches!(*name, "x" | "y") && same(&keyword.value, color))
    })
}

fn drop_keyword(checker: &Checker<'_>, call: &ExprCall, keyword: &Keyword) -> Option<Fix> {
    remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit)
}
