use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use super::{PlotlyCall, mapping_value};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/pattern-fill",
    name: "pattern-fill",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Tell groups apart with shades or labels, and not with hatching.",
};

const ADVICE: &str = "Tufte calls this moiré vibration the most common form of graphical clutter. Tell the groups \
     apart with shades of one color, or label them on the chart.";

/// Check a call that fills its marks or its area with hatching.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    match target {
        PlotlyCall::Express("area" | "bar" | "bar_polar" | "histogram" | "timeline") => {
            let is_column =
                |value: &Expr| value.is_string_literal_expr() || value.is_f_string_expr();
            report_keyword(checker, call, "pattern_shape", is_column, |shape| {
                format!("pattern_shape={shape} tells the groups apart by hatching. {ADVICE}")
            });
        }
        PlotlyCall::GraphObjects(
            "Bar" | "Barpolar" | "Funnelarea" | "Histogram" | "Icicle" | "Pie" | "Sunburst"
            | "Treemap",
        ) => {
            let message = |shape: &str| {
                format!("The pattern shape {shape} fills the marks with hatching. {ADVICE}")
            };
            if !report_keyword(
                checker,
                call,
                "marker_pattern_shape",
                draws_pattern,
                message,
            ) && let Some(shape) = nested_marker_pattern(checker, call)
            {
                let message = message(checker.slice(shape));
                checker.report(&RULE, call.range(), message);
            }
        }
        PlotlyCall::GraphObjects("Scatter") => {
            let message = |shape: &str| {
                format!("The fill pattern {shape} fills the area with hatching. {ADVICE}")
            };
            if !report_keyword(checker, call, "fillpattern_shape", draws_pattern, message)
                && let Some(pattern) = call.arguments.find_keyword("fillpattern")
                && let Some(shape) = mapping_value(checker, &pattern.value, "shape")
                    .filter(|shape| draws_pattern(shape))
            {
                let message = message(checker.slice(shape));
                checker.report(&RULE, call.range(), message);
            }
        }
        _ => {}
    }
}

/// Report the call if the argument `name` draws a pattern, with a fix that drops the argument.
fn report_keyword(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    name: &str,
    is_pattern: impl Fn(&Expr) -> bool,
    message: impl Fn(&str) -> String,
) -> bool {
    let Some(keyword) = call
        .arguments
        .find_keyword(name)
        .filter(|keyword| is_pattern(&keyword.value))
    else {
        return false;
    };
    let message = message(checker.slice(&keyword.value));
    let fix = remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    true
}

/// Returns `true` for a pattern shape, or a list with one. The shape `""` draws no pattern.
fn draws_pattern(shape: &Expr) -> bool {
    let is_shape = |expr: &Expr| match expr {
        Expr::StringLiteral(text) => !text.value.is_empty(),
        Expr::FString(_) => true,
        _ => false,
    };
    is_shape(shape) || matches!(shape, Expr::List(shapes) if shapes.iter().any(is_shape))
}

/// The shape in `marker=dict(pattern=dict(shape=...))` or `marker_pattern=dict(shape=...)`, with
/// `dict(...)` or `{...}`, anywhere in the arguments of a trace.
fn nested_marker_pattern(checker: &Checker<'_>, call: &ExprCall) -> Option<TextRange> {
    let shape_of = |pattern: &Expr| {
        mapping_value(checker, pattern, "shape")
            .filter(|shape| draws_pattern(shape))
            .map(Ranged::range)
    };
    let mut found = call
        .arguments
        .find_keyword("marker_pattern")
        .and_then(|pattern| shape_of(&pattern.value));
    for argument in call.arguments.iter_source_order() {
        any_over_expr(argument.value(), |expr| {
            // `go.bar.Marker(pattern=...)` holds the pattern as a `dict` does.
            let pattern = match expr {
                Expr::Call(marker) => marker
                    .arguments
                    .find_keyword("pattern")
                    .map(|keyword| &keyword.value),
                _ => mapping_value(checker, expr, "pattern"),
            };
            found = found.or_else(|| pattern.and_then(shape_of));
            found.is_some()
        });
    }
    found
}
