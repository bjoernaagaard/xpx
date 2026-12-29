use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/pie-chart",
    name: "pie-chart",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare shares on a common scale instead of as angles.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Evidence;
    use crate::rules::plotly::{
        append_keywords, rename_callee,
        typed::{Kind, Site, figure, graph_trace, member, moving_cell, same_figure, suite},
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, Stmt};
    use ruff_text_size::Ranged;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>) {
        let Some(proof) = site.proof(checker) else {
            return;
        };
        let faceted = site.kind == Kind::Express("pie")
            && ["facet_col", "facet_row"]
                .iter()
                .any(|key| site.keyword(key).is_some_and(|v| !v.is_none_literal_expr()));
        let context = if site.kind == Kind::Graph("Pie") {
            several(checker, site)
        } else {
            None
        };
        let message = if faceted {
            "Facets draw several pies. Compare the groups with px.bar on a common scale."
        } else if context.is_some() {
            "This pie is one of several in the figure. Use bars on a shared scale or a table."
        } else {
            "A pie chart asks readers to compare angles. Show the shares as sorted bars or use a table."
        };
        let mut diagnostic = checker.diagnostic(&RULE, site.call.range(), message);
        diagnostic.evidence.push(proof);
        diagnostic.evidence.extend(context);
        if !crate::edits::in_f_string(checker) {
            diagnostic.fix = bar_fix(checker, site);
        }
        checker.emit(diagnostic);
    }

    /// Unknown containers do not invalidate the constructor proof, only the comparison.
    fn several<'a>(checker: &Checker<'a>, site: Site<'a>) -> Option<Evidence> {
        let semantic = checker.semantic();
        match semantic.current_expression_parent()? {
            Expr::List(list) => {
                let outer = semantic.current_expression_grandparent()?.as_call_expr()?;
                if outer.arguments.find_argument_value("data", 0)?.range() != list.range()
                    || !list.elts.iter().any(|e| {
                        e.range() != site.call.range()
                            && e.as_call_expr()
                                .is_some_and(|c| graph_trace(checker, c, "Pie"))
                    })
                {
                    return None;
                }
                if graph_trace(checker, outer, "Figure")
                    || graph_trace(checker, outer, "FigureWidget")
                {
                    return member(checker, &outer.func);
                }
                let attr = outer.func.as_attribute_expr()?;
                if attr.attr.as_str() != "add_traces" {
                    return None;
                }
                figure(checker, &attr.value)
            }
            Expr::Call(add) => {
                let attr = add.func.as_attribute_expr()?;
                if attr.attr.as_str() != "add_trace"
                    || !attr.value.is_name_expr()
                    || add.arguments.args.first()?.range() != site.call.range()
                {
                    return None;
                }
                let proof = figure(checker, &attr.value)?;
                if moving_cell(checker, add) {
                    return Some(proof);
                }
                let sibling = suite(checker)?.iter().any(|stmt| {
                    let Stmt::Expr(s) = stmt else { return false };
                    let Expr::Call(other) = &*s.value else { return false };
                    let Expr::Attribute(target) = &*other.func else { return false };
                    other.range() != add.range()
                        && target.attr.as_str() == "add_trace"
                        && same_figure(checker, &attr.value, &target.value)
                        && matches!(other.arguments.args.first(), Some(Expr::Call(trace)) if graph_trace(checker, trace, "Pie"))
                });
                sibling.then_some(proof)
            }
            _ => None,
        }
    }

    /// A domain subplot accepts pies but rejects bars. Require an unpositioned
    /// trace in a plain Figure rather than guessing from the receiver's type.
    fn plain_figure(checker: &Checker<'_>) -> Option<()> {
        let semantic = checker.semantic();
        let mut data = semantic.current_expression()?;
        let mut parent = semantic.current_expression_parent()?;
        if matches!(parent, Expr::List(_) | Expr::Tuple(_)) {
            data = parent;
            parent = semantic.current_expression_grandparent()?;
        }
        let call = parent.as_call_expr()?;
        let args = &call.arguments;
        if graph_trace(checker, call, "Figure") {
            return (args.find_argument_value("data", 0)?.range() == data.range()).then_some(());
        }
        let attr = call.func.as_attribute_expr()?;
        let key = match attr.attr.as_str() {
            "add_trace" => "trace",
            "add_traces" => "data",
            _ => return None,
        };
        if args.len() != 1 || args.find_argument_value(key, 0)?.range() != data.range() {
            return None;
        }
        let origin = checker
            .facts()?
            .unchanged_call(&attr.value, call.range(), |method| {
                method == Some("set_subplots")
            })?;
        graph_trace(checker, origin, "Figure").then_some(())
    }

    fn bar_fix(checker: &Checker<'_>, site: Site<'_>) -> Option<Fix> {
        let args = &site.call.arguments;
        let express = matches!(site.kind, Kind::Express(_));
        if !express {
            plain_figure(checker)?;
        }
        let labels = if express { "names" } else { "labels" };
        let compatible = |name: &str| {
            name == labels
                || name == "values"
                || (express
                    && matches!(
                        name,
                        "data_frame"
                            | "facet_row"
                            | "facet_col"
                            | "facet_col_wrap"
                            | "title"
                            | "color"
                            | "labels"
                    ))
        };
        if args.args.len() > usize::from(express)
            || args.args.iter().any(Expr::is_starred_expr)
            || !args
                .keywords
                .iter()
                .all(|kw| kw.arg.as_deref().is_some_and(compatible))
        {
            return None;
        }
        let names = args.find_keyword(labels)?.arg.as_ref()?;
        let values = args.find_keyword("values")?.arg.as_ref()?;
        Some(Fix::unsafe_edits(
            rename_callee(site.call, if express { "bar" } else { "Bar" })?,
            [
                Edit::range_replacement("y".into(), names.range()),
                Edit::range_replacement("x".into(), values.range()),
                append_keywords(checker, args, "orientation=\"h\"")?,
            ],
        ))
    }
}
