use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/spline-line",
    name: "spline-line",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Join measured points with straight segments instead of splines.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        is_string, mapping_value,
        typed::{Kind, Site, replace},
    };
    use ruff_text_size::Ranged;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        match site.kind {
            Kind::Graph(
                "Scatter" | "Scattercarpet" | "Scatterpolar" | "Scattersmith" | "Scatterternary",
            )
            | Kind::Express("area" | "line" | "line_polar" | "line_ternary")
            | Kind::Method("update_traces") => {}
            _ => return,
        }
        let nested = site
            .keyword("line")
            .filter(|_| matches!(site.kind, Kind::Graph(_)))
            .and_then(|line| mapping_value(checker, line, "shape"));
        for value in [site.keyword("line_shape"), nested]
            .into_iter()
            .flatten()
            .filter(|v| is_string(v, "spline"))
        {
            site.report(
                checker,
                &RULE,
                value.range(),
                "Spline interpolation can overshoot the measured values. Use \
                 linear interpolation to join the points.",
                replace(checker, value, "\"linear\""),
            );
        }
    }
}
