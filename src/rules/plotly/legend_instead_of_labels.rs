use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/legend-instead-of-labels",
    name: "legend-instead-of-labels",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Label a few lines directly instead of using a legend.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        append_keywords, has_unpacked_keywords, is_string,
        typed::{Kind, Site, constructed_by, graph_trace, has_any, same_figure, suite},
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{
        Expr, ExprCall, Stmt,
        helpers::{any_over_body, any_over_stmt},
    };
    use ruff_text_size::Ranged;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let args = &site.call.arguments;
        let siblings;
        let lines = match site.kind {
            Kind::Express("line")
                if site.keyword("line_group").is_none()
                    && !has_unpacked_keywords(args)
                    && (site
                        .keyword("color")
                        .is_some_and(Expr::is_string_literal_expr)
                        || site
                            .keyword("y")
                            .and_then(Expr::as_list_expr)
                            .is_some_and(|ys| {
                                (2..=4).contains(&ys.elts.len())
                                    && ys.elts.iter().all(Expr::is_string_literal_expr)
                            })) =>
            {
                Vec::new()
            }
            Kind::Graph(_) => {
                let Some(Expr::List(data)) = args.find_argument_value("data", 0) else {
                    return;
                };
                if !(2..=4).contains(&data.elts.len())
                    || !data.elts.iter().all(|v| named(checker, v))
                {
                    return;
                }
                data.elts.iter().filter_map(Expr::as_call_expr).collect()
            }
            Kind::Method("add_trace") => {
                let Some(group) = suite(checker) else { return };
                siblings = group;
                let Some(lines) = added_lines(checker, site, &siblings) else {
                    return;
                };
                lines
            }
            _ => return,
        };
        if ["showlegend", "annotation", "textposition", "+text", "text+"]
            .iter()
            .any(|word| checker.source().contains(word))
            || any_over_body(checker.module_body(), |expr| {
                let Expr::Call(call) = expr else { return false };
                matches!(&*call.func, Expr::Attribute(attr) if attr.attr.as_str() == "update_traces")
                    && call
                        .arguments
                        .find_keyword("mode")
                        .is_some_and(|kw| is_string(&kw.value, "markers"))
            })
        {
            return;
        }
        site.report(
            checker,
            &RULE,
            site.call.range(),
            "A legend makes readers look back and forth. Write each name at \
             the end of its line and set showlegend=False.",
            labels(checker, &lines),
        );
    }

    fn named(checker: &Checker<'_>, trace: &Expr) -> bool {
        let Expr::Call(trace) = trace else {
            return false;
        };
        trace.arguments.find_keyword("name").is_some()
            && !has_unpacked_keywords(&trace.arguments)
            && !trace
                .arguments
                .find_keyword("mode")
                .is_some_and(|k| is_string(&k.value, "markers"))
            && graph_trace(checker, trace, "Scatter")
    }

    fn added_lines<'a, 's>(
        checker: &Checker<'a>,
        site: Site<'a>,
        siblings: &'s [Stmt],
    ) -> Option<Vec<&'s ExprCall>> {
        let receiver = site.receiver()?;
        if checker.in_loop()
            || !receiver.is_name_expr()
            || !named(checker, site.call.arguments.args.first()?)
            || !constructed_by(checker, receiver, |origin| {
                matches!(origin.kind, Kind::Graph("Figure" | "FigureWidget"))
                    && origin.call.arguments.args.is_empty()
                    && origin.keyword("data").is_none()
            })
        {
            return None;
        }
        let mut traces = Vec::new();
        for stmt in siblings {
            if !any_over_stmt(stmt, |e| {
                let Expr::Call(call) = e else { return false };
                let Expr::Attribute(attr) = &*call.func else {
                    return false;
                };
                attr.attr.starts_with("add_")
                    && !matches!(
                        attr.attr.as_str(),
                        "add_annotation"
                            | "add_shape"
                            | "add_layout_image"
                            | "add_vline"
                            | "add_hline"
                            | "add_vrect"
                            | "add_hrect"
                    )
                    && same_figure(checker, receiver, &attr.value)
            }) {
                continue;
            }
            let Stmt::Expr(expr) = stmt else { return None };
            let call = expr.value.as_call_expr()?;
            let attr = call.func.as_attribute_expr()?;
            if (traces.is_empty() && call.range() != site.call.range())
                || attr.attr.as_str() != "add_trace"
                || call.arguments.len() != 1
                || !same_figure(checker, receiver, &attr.value)
            {
                return None;
            }
            let trace = call.arguments.args.first()?;
            if !named(checker, trace) {
                return None;
            }
            traces.push(trace.as_call_expr()?);
            if traces.len() > 4 {
                return None;
            }
        }
        (traces.len() >= 2).then_some(traces)
    }

    fn labels(checker: &Checker<'_>, lines: &[&ExprCall]) -> Option<Fix> {
        let mut edits = Vec::new();
        for trace in lines {
            let args = &trace.arguments;
            let name = args.find_keyword("name")?.value.as_string_literal_expr()?;
            let Expr::List(y) = &args.find_keyword("y")?.value else {
                return None;
            };
            if y.elts.is_empty()
                || y.elts.iter().any(Expr::is_starred_expr)
                || has_any(
                    args,
                    &["text", "texttemplate", "textposition", "showlegend"],
                )
                || name.as_single_part_string().is_none()
            {
                return None;
            }
            let mode = if let Some(mode) = args.find_keyword("mode") {
                if !is_string(&mode.value, "lines")
                    || checker.indexer().comment_ranges().intersects(mode.range())
                {
                    return None;
                }
                edits.push(Edit::range_replacement(
                    "\"lines+text\"".into(),
                    mode.value.range(),
                ));
                ""
            } else {
                "mode=\"lines+text\", "
            };
            let text = format!(
                "{mode}text=[{}{}], textposition=\"middle right\", showlegend=False",
                "\"\", ".repeat(y.elts.len() - 1),
                checker.slice(name)
            );
            edits.push(append_keywords(checker, args, &text)?);
        }
        Some(Fix::unsafe_edits(edits.pop()?, edits))
    }
}
