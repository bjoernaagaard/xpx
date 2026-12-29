use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/free-facet-scales",
    name: "free-facet-scales",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep scales shared across panels showing the same measure.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::typed::{
        Kind, Site, constructed_by, facetable, graph_trace, has_any, moving_cell, remove,
    };
    use regex::Regex;
    use ruff_python_ast::Expr;
    use ruff_text_size::Ranged;
    use std::sync::LazyLock;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let Some(receiver) = site.receiver() else {
            return;
        };
        if site.kind == Kind::Method("add_trace") {
            if repeated_measure(checker, site)
                && constructed_by(checker, receiver, |origin| {
                    origin.kind == Kind::Subplots && origin.keyword("shared_yaxes").is_none()
                })
            {
                site.report(
                    checker,
                    &RULE,
                    site.call.range(),
                    "The loop shows the same measure in panels with independent \
                     scales. Pass shared_yaxes=\"all\" to make_subplots.",
                    None,
                );
            }
        } else if let Some(kw) = site.call.arguments.find_keyword("matches")
            && kw.value.is_none_literal_expr()
            && constructed_by(checker, receiver, |origin| {
                matches!(origin.kind, Kind::Express(name) if facetable(name) || name == "pie")
                    && has_any(
                        &origin.call.arguments,
                        &["facet_col", "facet_row", "facet_col_wrap"],
                    )
            })
        {
            site.report(
                checker,
                &RULE,
                site.call.range(),
                "matches=None gives each facet its own scale. Drop it to keep \
                 comparable values aligned.",
                remove(checker, &site.call.arguments, kw),
            );
        }
    }

    fn repeated_measure(checker: &Checker<'_>, site: Site<'_>) -> bool {
        static EXPLICIT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"matches|shared_yaxes|yaxis[0-9]*_range|update_yaxes\([^)]*range")
                .expect("explicit panel scales")
        });
        let Some(Expr::Call(trace)) = site.call.arguments.args.first() else {
            return false;
        };
        let Some(Expr::Subscript(y)) = trace.arguments.find_keyword("y").map(|k| &k.value) else {
            return false;
        };
        let Expr::StringLiteral(key) = &*y.slice else {
            return false;
        };
        !["value", "values"]
            .iter()
            .any(|k| key.value.to_str().eq_ignore_ascii_case(k))
            && site.keyword("secondary_y").is_none()
            && trace.arguments.find_keyword("yaxis").is_none()
            && moving_cell(checker, site.call)
            && ["Scatter", "Scattergl", "Bar", "Box", "Violin"]
                .iter()
                .any(|name| graph_trace(checker, trace, name))
            && !EXPLICIT.is_match(checker.source())
    }
}
