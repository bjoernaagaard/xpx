use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{PlotlyCall, rename_callee};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/sunburst-as-pie",
    name: "sunburst-as-pie",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Show values as bars or in a table, and not as wedges in rings.",
};

const MESSAGE: &str = "A sunburst draws each value as a wedge, and a wedge in an outer ring gets more area for each \
     degree than one in an inner ring. A shop of 45 was drawn with 2.25 times the area of the \
     region of 60 around it. Tufte rejects pie charts for their failure to order numbers along a \
     visual dimension. Show the leaves as a sorted px.bar with color for the parent, or the values \
     as a go.Table when they are few.";

/// Check a sunburst that draws numbers.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let arguments = &call.arguments;
    let has_values = arguments.find_keyword("values").is_some();
    let treemap = match target {
        // With `path` alone, px counts the rows of each group.
        PlotlyCall::Express("sunburst")
            if has_values || arguments.find_keyword("path").is_some() =>
        {
            "treemap"
        }
        PlotlyCall::GraphObjects("Sunburst") if has_values => "Treemap",
        _ => return,
    };
    // `go.Treemap` rejects these arguments. The spec keeps the fix for `leaf`.
    let is_sunburst_only = arguments.keywords.iter().any(|keyword| {
        keyword.arg.as_deref().is_some_and(|name| {
            matches!(name, "rotation" | "insidetextorientation" | "leaf")
                || name.starts_with("leaf_")
        })
    });
    let fix = (!is_sunburst_only)
        .then(|| rename_callee(call, treemap))
        .flatten()
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
