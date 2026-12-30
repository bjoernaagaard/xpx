use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::PlotlyCall;
use crate::checker::Checker;
use crate::edits::append_argument_edit;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/box-plot-ink",
    name: "box-plot-ink",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Reduce the ink of a box plot that only shows a five-number summary.",
};

const MESSAGE: &str = "Tufte's quartile plot reduces box outlines when only a five-number summary is needed. If that \
     suits this figure, compute the minimum, quartiles, median and maximum and draw an offset \
     middle half with a median gap using go.Scatter with mode='lines'. Default box whiskers end at \
     sample values within the 1.5 IQR fences, which can differ from the minimum and maximum, so \
     retain the box when its outlier, notch or hover information matters. Choose on statistical \
     and aesthetic grounds. The unsafe fix strips box fill, thins lines and hides points \
     (including outliers), so apply it only when a minimal box outline suits the figure.";

const MINIMAL_BOX: &str = "fillcolor=\"rgba(0,0,0,0)\", line_width=1";

/// Check a box plot of one variable whose call sets no style and no statistic.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let is_express = match target {
        PlotlyCall::Express("box") => true,
        PlotlyCall::GraphObjects("Box") => false,
        _ => return,
    };
    let arguments = &call.arguments;
    let has_choice = arguments.keywords.iter().any(|keyword| {
        keyword
            .arg
            .as_deref()
            .is_none_or(|name| is_deliberate(name) || (is_express && splits_boxes(name)))
    });
    if has_choice
        || arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.find_keyword("x").is_some() == arguments.find_keyword("y").is_some()
    {
        return;
    }
    let fix = if is_express {
        // `px.box` takes no style of the trace, so the figure sets it.
        append_argument_edit(checker, arguments, "points=False").map(|points| {
            let style = format!(".update_traces({MINIMAL_BOX})");
            Fix::unsafe_edits(points, [Edit::insertion(style, call.end())])
        })
    } else {
        append_argument_edit(
            checker,
            arguments,
            &format!("boxpoints=False, {MINIMAL_BOX}"),
        )
        .map(Fix::unsafe_edit)
    };
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

/// Returns `true` for an argument that shows a choice of statistic or style.
fn is_deliberate(name: &str) -> bool {
    matches!(
        name,
        "points"
            | "boxpoints"
            | "notched"
            | "notchwidth"
            | "notchspan"
            | "boxmean"
            | "mean"
            | "sd"
            | "sizemode"
            | "quartilemethod"
            | "q1"
            | "median"
            | "q3"
            | "lowerfence"
            | "upperfence"
            | "fillcolor"
            | "line"
            | "marker"
            | "whiskerwidth"
            | "width"
            | "jitter"
            | "pointpos"
            | "boxmode"
            | "orientation"
    ) || name.starts_with("line_")
        || name.starts_with("marker_")
}

/// Returns `true` for a px argument that draws several groups or panels.
fn splits_boxes(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "facet_row"
            | "facet_col"
            | "facet_col_wrap"
            | "animation_frame"
            | "animation_group"
    )
}
