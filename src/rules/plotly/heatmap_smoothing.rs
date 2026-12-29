use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/heatmap-smoothing",
    name: "heatmap-smoothing",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Show measured cells or image pixels without smoothing.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        is_string,
        typed::{Kind, Site, replace},
    };
    use ruff_text_size::Ranged;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let Some(value) = site.keyword("zsmooth") else {
            return;
        };
        let message = match site.kind {
            Kind::Graph("Image")
                if site.keyword("source").is_some() && is_string(value, "fast") =>
            {
                "Smoothing blends neighboring image pixels. Use zsmooth=False to show the original pixels."
            }
            Kind::Graph("Heatmap") if is_string(value, "fast") || is_string(value, "best") => {
                "Smoothing blends neighboring cells. Use zsmooth=False to show each measured value."
            }
            Kind::Graph("Histogram2d") | Kind::Method("update_traces")
                if is_string(value, "best") =>
            {
                "Smoothing blends neighboring cells. Use zsmooth=False to show each measured value."
            }
            _ => return,
        };
        site.report(
            checker,
            &RULE,
            value.range(),
            message,
            replace(checker, value, "False"),
        );
    }
}
