use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/dual-y-axis",
    name: "dual-y-axis",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Split overlaid axes into panels with a shared x axis.",
};

#[cfg(feature = "typed")]
pub(super) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::plotly::{
        append_keywords,
        typed::{Kind, Setting, Site, suite},
    };
    use regex::Regex;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, Stmt};
    use ruff_text_size::Ranged;
    use std::sync::LazyLock;

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, site: Site<'a>, field: Setting<'a>) {
        static AXIS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[xy][0-9]*$").expect("valid overlay axis"));
        let fix = match (site.kind, field.name) {
            (Kind::Subplots, "secondary_y")
                if field.parent == Some("specs")
                    && field
                        .value
                        .as_boolean_literal_expr()
                        .is_some_and(|b| b.value) =>
            {
                split(checker, site)
            }
            (_, "overlaying")
                if layout(checker, site)
                    && field
                        .value
                        .as_string_literal_expr()
                        .is_some_and(|s| AXIS.is_match(s.value.to_str()))
                    && !field
                        .container
                        .fields(field.parent)
                        .any(|s| s.name == "matches") =>
            {
                None
            }
            _ => return,
        };
        site.report(
            checker,
            &RULE,
            field.written_range(checker),
            "With independent overlaid axes, the chosen ranges determine where \
             lines cross. Use separate panels with a shared x axis or normalize both series.",
            fix,
        );
    }

    fn layout<'a>(checker: &Checker<'a>, site: Site<'a>) -> bool {
        let is_layout = |kind| {
            matches!(
                kind,
                Kind::Graph("Figure" | "FigureWidget" | "Layout") | Kind::Method("update_layout")
            )
        };
        if is_layout(site.kind) {
            return true;
        }
        if site.kind != Kind::Axis {
            return false;
        }
        // A standalone YAxis has no layout context. Only an enclosing Plotly
        // layout (including an update on a proven figure) establishes one.
        checker
            .semantic()
            .current_expressions()
            .skip(1)
            .filter_map(Expr::as_call_expr)
            .filter_map(|call| Site::new(checker, call))
            .any(|parent| is_layout(parent.kind) && parent.proof(checker).is_some())
    }

    /// Only split the written one-cell, two-trace recipe. Multi-cell layouts need a design decision.
    fn split(checker: &Checker<'_>, site: Site<'_>) -> Option<Fix> {
        let Stmt::Assign(assign) = checker.semantic().current_statement() else {
            return None;
        };
        let [Expr::Name(fig)] = assign.targets.as_slice() else {
            return None;
        };
        let args = &site.call.arguments;
        if assign.value.range() != site.call.range()
            || args.len() != 1
            || checker.indexer().comment_ranges().intersects(args.range())
        {
            return None;
        }
        let [Expr::List(row)] = site.keyword("specs")?.as_list_expr()?.elts.as_slice() else {
            return None;
        };
        let [cell] = row.elts.as_slice() else {
            return None;
        };
        if !matches!(cell, Expr::Dict(d) if d.items.len() == 1)
            && !matches!(cell, Expr::Call(c) if c.arguments.len() == 1)
        {
            return None;
        }
        let [first, second, rest @ ..] = suite(checker)?.next_siblings() else {
            return None;
        };
        if ruff_python_ast::helpers::any_over_body(rest, |expr| {
            let Expr::Attribute(attr) = expr else {
                return false;
            };
            matches!(&*attr.value, Expr::Name(n) if n.id == fig.id) && attr.attr.as_str() != "show"
        }) {
            return None;
        }
        let mut changes = Vec::new();
        let mut rows = [false; 2];
        for stmt in [first, second] {
            let Stmt::Expr(expr) = stmt else { return None };
            let call = expr.value.as_call_expr()?;
            let attr = call.func.as_attribute_expr()?;
            if attr.attr.as_str() != "add_trace"
                || attr.value.as_name_expr()?.id != fig.id
                || call.arguments.len() != 2
                || call.arguments.args.len() != 1
            {
                return None;
            }
            let kw = call.arguments.find_keyword("secondary_y")?;
            let secondary = kw.value.as_boolean_literal_expr()?.value;
            rows[usize::from(secondary)] = true;
            changes.push(Edit::range_replacement(
                "row".into(),
                kw.arg.as_ref()?.range(),
            ));
            changes.push(Edit::range_replacement(
                if secondary { "2" } else { "1" }.into(),
                kw.value.range(),
            ));
            changes.push(append_keywords(checker, &call.arguments, "col=1")?);
        }
        if rows != [true, true] {
            return None;
        }
        Some(Fix::unsafe_edits(
            Edit::range_replacement("(rows=2, cols=1, shared_xaxes=True)".into(), args.range()),
            changes,
        ))
    }
}
