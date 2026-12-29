use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/area-axis-without-zero",
    name: "area-axis-without-zero",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Start the value axis of a filled area at zero.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        has_unpacked_keywords, is_string,
        typed::{Kind, Site, constructed_by, cut_range, graph_trace, has_any, log_axis, y_range},
    };
    use ruff_python_ast::helpers::any_over_expr;
    use ruff_text_size::Ranged;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let range = if site.kind == Kind::Express("area") {
            site.keyword("range_y")
        } else {
            y_range(checker, site)
        };
        let Some(value) = range else { return };
        let Some(fix) = cut_range(checker, value) else {
            return;
        };
        let area = |origin: Site<'a>| match origin.kind {
            Kind::Express("area") => {
                !has_unpacked_keywords(&origin.call.arguments)
                    && !has_any(&origin.call.arguments, &["orientation", "log_y"])
            }
            Kind::Graph("Figure" | "FigureWidget") => origin
                .call
                .arguments
                .find_argument_value("data", 0)
                .is_some_and(|data| {
                    any_over_expr(data, |e| {
                        e.as_call_expr().is_some_and(|trace| {
                            trace
                                .arguments
                                .find_keyword("fill")
                                .is_some_and(|k| is_string(&k.value, "tozeroy"))
                                && !has_unpacked_keywords(&trace.arguments)
                                && (graph_trace(checker, trace, "Scatter")
                                    || graph_trace(checker, trace, "Scattergl"))
                        })
                    })
                }),
            _ => false,
        };
        let matches = if matches!(site.kind, Kind::Method(_)) {
            !log_axis(checker)
                && site
                    .receiver()
                    .is_some_and(|r| constructed_by(checker, r, area))
        } else {
            area(site)
        };
        if matches {
            site.report(
                checker,
                &RULE,
                value.range(),
                "The area axis starts above zero, so the fill height no longer \
                 represents its value. Start at zero or use a line chart.",
                Some(fix),
            );
        }
    }
}
