use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, ExprCall};
use ruff_text_size::Ranged;

use super::PlotlyCall;
use crate::checker::Checker;
use crate::edits::append_argument_edit;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/gauge-indicator",
    name: "gauge-indicator",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Show one number as a number, and not on a dial.",
};

const MESSAGE: &str = "A gauge spends a dial on one number. mode=\"gauge+number\" drew 8 shapes and 7 labels for a \
     value that mode=\"number\" shows with 2 labels. Tufte asks for more data in the same space, \
     and calls a graphic that sells style a duck. Show the number with mode=\"number+delta\", or \
     put a series of values in one small chart.";

/// Check an indicator whose mode draws a dial.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let PlotlyCall::GraphObjects("Indicator") = target else {
        return;
    };
    let arguments = &call.arguments;
    let draws_gauge = arguments.find_keyword("mode").is_some_and(|mode| {
        (mode.value.is_string_literal_expr() || mode.value.is_f_string_expr())
            && checker.slice(&mode.value).contains("gauge")
    });
    let is_bullet = arguments.iter_source_order().any(|argument| {
        any_over_expr(argument.value(), |expr| {
            (expr.is_string_literal_expr() || expr.is_f_string_expr())
                && checker.slice(expr).contains("bullet")
        })
    });
    if !draws_gauge || is_bullet {
        return;
    }
    let fix = bullet_shape(checker, arguments).map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

/// Draw a bar in place of the dial. plotly applies `gauge_shape` after `gauge`, so the range and
/// the thresholds in `gauge` stay in place.
fn bullet_shape(checker: &Checker<'_>, arguments: &Arguments) -> Option<Edit> {
    if has_keyword_unpacking(arguments) {
        return None;
    }
    match arguments.find_keyword("gauge_shape") {
        Some(shape) => (!checker
            .indexer()
            .comment_ranges()
            .intersects(shape.value.range()))
        .then(|| Edit::range_replacement("\"bullet\"".to_owned(), shape.value.range())),
        None => append_argument_edit(checker, arguments, "gauge_shape=\"bullet\""),
    }
}
