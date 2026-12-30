use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::PlotlyCall;
use crate::checker::Checker;
use crate::edits::append_argument_edit;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/mercator-choropleth",
    name: "mercator-choropleth",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Draw a map of shaded regions with a projection that keeps areas.",
};

const DEFAULT_MESSAGE: &str = "px.choropleth sets no projection, and plotly then draws the equirectangular projection, which \
     stretches land far from the equator, so a shaded region near a pole looks larger than the \
     same region near the equator. Wilke recommends a projection that reproduces areas accurately \
     for maps that compare regions. Use projection=\"eckert4\" for the world or \
     projection=\"albers usa\" for the United States.";

/// Check a map of shaded regions.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let PlotlyCall::Express("choropleth") = target else {
        return;
    };
    let arguments = &call.arguments;
    let Some(projection) = arguments.find_keyword("projection") else {
        // The figure can set the projection after the call.
        if checker.source().contains("projection") {
            return;
        }
        let fix = (!has_keyword_unpacking(arguments))
            .then(|| append_argument_edit(checker, arguments, "projection=\"eckert4\""))
            .flatten()
            .map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, call.range(), DEFAULT_MESSAGE, fix);
        return;
    };
    let Expr::StringLiteral(name) = &projection.value else {
        return;
    };
    if !matches!(name.value.to_str(), "mercator" | "equirectangular") {
        return;
    }
    let message = format!(
        "projection={} stretches land far from the equator, so a shaded region near a pole looks \
         larger than the same region near the equator. Wilke recommends a projection that \
         reproduces areas accurately for maps that compare regions. Use projection=\"eckert4\" for \
         the world or projection=\"albers usa\" for the United States.",
        checker.slice(name)
    );
    let fix = (!checker.indexer().comment_ranges().intersects(name.range())).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            "\"eckert4\"".to_owned(),
            name.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
