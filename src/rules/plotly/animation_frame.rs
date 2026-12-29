use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/animation-frame",
    name: "animation-frame",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare frames side by side instead of from memory.",
};

#[cfg(feature = "typed")]
pub(super) use typed::{check, check_assignment};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        append_keywords, has_unpacked_keywords,
        typed::{Kind, Site, facetable, figure, report},
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, StmtAssign};
    use ruff_text_size::Ranged;

    const FRAMES: &str = "Animation makes readers compare frames from memory. Use make_subplots to display comparable frames side by side.";

    fn own_frames(value: &Expr) -> bool {
        !value.is_none_literal_expr()
            && !matches!(value, Expr::List(l) if l.elts.is_empty())
            && !matches!(value, Expr::Attribute(a) if a.attr.as_str() == "frames")
    }

    pub(crate) fn check_assignment<'a>(checker: &mut Checker<'a>, assign: &'a StmtAssign) {
        if let [Expr::Attribute(attr)] = assign.targets.as_slice()
            && attr.attr.as_str() == "frames"
            && own_frames(&assign.value)
            && let Some(proof) = figure(checker, &attr.value)
        {
            report(checker, &RULE, assign.range(), FRAMES, proof, None);
        }
    }

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let args = &site.call.arguments;
        let Kind::Express(name) = site.kind else {
            if let Some(frames) = args.find_keyword("frames")
                && own_frames(&frames.value)
            {
                site.report(checker, &RULE, frames.range(), FRAMES, None);
            }
            return;
        };
        let Some(frame) = args
            .find_keyword("animation_frame")
            .filter(|kw| kw.value.is_string_literal_expr())
        else {
            return;
        };
        if facetable(name) {
            let fix = if site.keyword("facet_col").is_none() && !has_unpacked_keywords(args) {
                let Some(arg) = &frame.arg else { return };
                let rename = Edit::range_replacement("facet_col".into(), arg.range());
                let wrap = site
                    .keyword("facet_col_wrap")
                    .is_none()
                    .then(|| append_keywords(checker, args, "facet_col_wrap=4"))
                    .flatten();
                Some(Fix::unsafe_edits(rename, wrap))
            } else {
                None
            };
            site.report(
                checker,
                &RULE,
                site.call.range(),
                "Animation makes readers compare frames from memory. Use facet_col \
                 to show frames side by side.",
                fix,
            );
        } else if matches!(
            name,
            "bar_polar"
                | "choropleth_map"
                | "density_map"
                | "line_3d"
                | "line_map"
                | "line_polar"
                | "line_ternary"
                | "scatter_3d"
                | "scatter_map"
                | "scatter_polar"
                | "scatter_ternary"
        ) {
            site.report(checker, &RULE, site.call.range(), FRAMES, None);
        }
    }
}
