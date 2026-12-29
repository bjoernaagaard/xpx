use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/bar-axis-without-zero",
    name: "bar-axis-without-zero",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Start the value axis of a bar chart at zero.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        has_unpacked_keywords, is_string, mapping_value,
        typed::{
            Kind, Site, constructed_by, cut_range, enclosing_suites, graph_trace, has_any,
            log_axis, same_figure, y_range,
        },
    };
    use ruff_python_ast::{
        Arguments, Expr,
        helpers::{any_over_expr, any_over_stmt},
    };
    use ruff_text_size::Ranged;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let range = match site.kind {
            Kind::Express("bar")
                if site
                    .keyword("orientation")
                    .is_some_and(|v| is_string(v, "h"))
                    && !has_any(&site.call.arguments, &["base", "log_x"])
                    && !has_unpacked_keywords(&site.call.arguments) =>
            {
                site.keyword("range_x")
            }
            Kind::Express(_) if vertical(checker, site) => site.keyword("range_y"),
            Kind::Method(_) => y_range(checker, site),
            Kind::Graph(_) => layout_range(checker, site),
            _ => None,
        };
        let Some(value) = range else { return };
        let Some(fix) = cut_range(checker, value) else {
            return;
        };
        if !matches!(site.kind, Kind::Express(_)) && (log_axis(checker) || !has_bars(checker, site))
        {
            return;
        }
        site.report(
            checker,
            &RULE,
            value.range(),
            "The bar axis starts above zero, so bar lengths no longer \
             represent the values. Start at zero or plot the values as points.",
            Some(fix),
        );
    }

    fn has_bars<'a>(checker: &Checker<'a>, site: Site<'a>) -> bool {
        if matches!(site.kind, Kind::Graph(_)) {
            return vertical(checker, site);
        }
        let Some(receiver) = site.receiver() else {
            return false;
        };
        constructed_by(checker, receiver, |origin| vertical(checker, origin))
            || (constructed_by(checker, receiver, |origin| {
                matches!(origin.kind, Kind::Graph("Figure" | "FigureWidget"))
            }) && added_bar(checker, receiver))
    }

    fn vertical(checker: &Checker<'_>, site: Site<'_>) -> bool {
        let args = &site.call.arguments;
        match site.kind {
            Kind::Express("bar" | "histogram") => {
                (site.kind == Kind::Express("bar")
                    || (site.keyword("x").is_some() && site.keyword("y").is_none()))
                    && !has_any(args, &["orientation", "log_y", "base"])
                    && !has_unpacked_keywords(args)
            }
            Kind::Graph("Figure" | "FigureWidget") => args
                .find_argument_value("data", 0)
                .is_some_and(|data| contains_bar(checker, data, &["orientation", "base"])),
            _ => false,
        }
    }

    fn upright(args: &Arguments, excluded: &[&str]) -> bool {
        !has_any(args, excluded) && !has_unpacked_keywords(args)
    }

    fn contains_bar(checker: &Checker<'_>, data: &Expr, excluded: &[&str]) -> bool {
        any_over_expr(data, |expr| {
            expr.as_call_expr().is_some_and(|call| {
                graph_trace(checker, call, "Bar") && upright(&call.arguments, excluded)
            })
        })
    }

    fn added_bar(checker: &Checker<'_>, receiver: &Expr) -> bool {
        let excluded = &["orientation", "base", "yaxis"];
        enclosing_suites(checker).any(|siblings| {
            siblings
                .iter()
                .take_while(|stmt| stmt.end() <= receiver.start())
                .any(|stmt| {
                    any_over_stmt(stmt, |expr| {
                        let Expr::Call(call) = expr else { return false };
                        let Expr::Attribute(attr) = &*call.func else {
                            return false;
                        };
                        let upright = match attr.attr.as_str() {
                            "add_bar" => upright(&call.arguments, excluded),
                            "add_trace" | "add_traces" => call
                                .arguments
                                .find_argument_value(
                                    if attr.attr.as_str() == "add_trace" {
                                        "trace"
                                    } else {
                                        "data"
                                    },
                                    0,
                                )
                                .is_some_and(|data| contains_bar(checker, data, excluded)),
                            _ => false,
                        };
                        upright && same_figure(checker, receiver, &attr.value)
                    })
                })
        })
    }

    fn layout_range<'a>(checker: &Checker<'_>, site: Site<'a>) -> Option<&'a Expr> {
        if let Some(value) = site.keyword("layout_yaxis_range") {
            return Some(value);
        }
        let layout = site.keyword("layout")?;
        let axis = property(checker, layout, "Layout", "yaxis")?;
        property(checker, axis, "layout.YAxis", "range")
    }

    fn property<'a>(
        checker: &Checker<'_>,
        value: &'a Expr,
        constructor: &str,
        key: &str,
    ) -> Option<&'a Expr> {
        if let Some(call) = value.as_call_expr()
            && let Some(path) = checker
                .facts()?
                .provider()
                .library_member(&call.func, "plotly")
            && matches!(path.split_once('.'), Some(("graph_objects" | "graph_objs", name)) if name == constructor)
        {
            return Some(&call.arguments.find_keyword(key)?.value);
        }
        mapping_value(checker, value, key)
    }
}
