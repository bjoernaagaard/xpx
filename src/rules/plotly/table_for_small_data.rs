use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, UnaryOp};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use super::{PlotlyCall, has_unpacked_keywords, is_number, is_string, plotly_call, plotly_path};
use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/table-for-small-data",
    name: "table-for-small-data",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Show a few written numbers in a table, and not as bars or wedges.",
};

/// The arguments of a chart that a table shows as columns.
struct Columns {
    names: &'static str,
    values: &'static str,
}

/// Check a chart whose values are a few numbers written in the code.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let arguments = &call.arguments;
    let is_bar = matches!(
        target,
        PlotlyCall::Express("bar") | PlotlyCall::GraphObjects("Bar")
    );
    let columns = match target {
        PlotlyCall::Express("pie") => Columns {
            names: "names",
            values: "values",
        },
        PlotlyCall::GraphObjects("Pie") => Columns {
            names: "labels",
            values: "values",
        },
        _ if !is_bar => return,
        _ if arguments
            .find_keyword("orientation")
            .is_some_and(|orientation| is_string(&orientation.value, "h")) =>
        {
            Columns {
                names: "y",
                values: "x",
            }
        }
        _ => Columns {
            names: "x",
            values: "y",
        },
    };
    let Some(values) = arguments
        .find_keyword(columns.values)
        .map(|keyword| &keyword.value)
        .filter(|values| is_few_numbers(values))
    else {
        return;
    };
    if has_unpacked_keywords(arguments)
        || (matches!(target, PlotlyCall::GraphObjects(_)) && !is_only_trace(checker, call))
        || writes_values(checker, call)
    {
        return;
    }
    let numbers = checker.slice(values);
    let shown = if is_bar {
        format!(
            "This bar chart shows {numbers}, a few numbers written in the code, as bar lengths and \
             writes none of them. Four values drawn with px.bar got tick labels from 0 to 40 and \
             no value"
        )
    } else {
        format!(
            "This pie shows {numbers}, a few numbers written in the code, as angles and writes \
             them as percentages at most. Four values drawn with go.Pie wrote their shares and \
             none of the values"
        )
    };
    let message = format!(
        "{shown}, where go.Table wrote all four. Tufte writes that tables usually beat graphics \
         for small data sets of 20 numbers or less. Show them with \
         go.Table(cells=dict(values=[names, values]))."
    );
    let fix = table_fix(checker, call, target, &columns);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Match a list or a tuple of 1 to 20 written numbers.
fn is_few_numbers(values: &Expr) -> bool {
    let elements = match values {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return false,
    };
    (1..=20).contains(&elements.len())
        && elements.iter().all(|element| match element {
            Expr::UnaryOp(signed) => signed.op != UnaryOp::Not && is_number(&signed.operand),
            _ => is_number(element),
        })
}

/// Returns `true` if the current call is the whole data of a `go.Figure`.
fn is_only_trace(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let mut parents = checker.semantic().current_expressions().skip(1);
    let Some(mut parent) = parents.next() else {
        return false;
    };
    let mut data = call.range();
    let elements = match parent {
        Expr::List(list) => Some(&list.elts),
        Expr::Tuple(tuple) => Some(&tuple.elts),
        _ => None,
    };
    if let Some(elements) = elements {
        let Some(outer) = parents.next().filter(|_| elements.len() == 1) else {
            return false;
        };
        data = parent.range();
        parent = outer;
    }
    let Expr::Call(figure) = parent else {
        return false;
    };
    let Expr::Attribute(callee) = &*figure.func else {
        return false;
    };
    matches!(
        plotly_call(checker, callee, &figure.arguments),
        Some(PlotlyCall::GraphObjects("Figure" | "FigureWidget"))
    ) && figure
        .arguments
        .find_argument_value("data", 0)
        .is_some_and(|value| value.range() == data)
}

/// Returns `true` if the chart can write its values, in the call or later in the file.
fn writes_values(checker: &Checker<'_>, call: &ExprCall) -> bool {
    call.arguments.find_keyword("text").is_some()
        || ["textinfo", "texttemplate", "text_auto", "textposition"]
            .iter()
            .any(|name| checker.source().contains(name))
}

/// Write the names and the values as the columns of a `go.Table`.
fn table_fix(
    checker: &Checker<'_>,
    call: &ExprCall,
    target: PlotlyCall<'_>,
    columns: &Columns,
) -> Option<Fix> {
    let arguments = &call.arguments;
    // A table has no counterpart of other arguments, and a string names a column.
    let is_plain = arguments.args.is_empty()
        && arguments.keywords.iter().all(|keyword| {
            keyword.arg.as_deref().is_some_and(|name| {
                name == columns.names || name == columns.values || name == "orientation"
            }) && (!keyword.value.is_string_literal_expr()
                || keyword.arg.as_deref() == Some("orientation"))
        });
    if !is_plain
        || checker.indexer().comment_ranges().intersects(call.range())
        || !checker.semantic().has_builtin_binding("dict")
    {
        return None;
    }
    let (header, cells): (Vec<_>, Vec<_>) = [columns.names, columns.values]
        .into_iter()
        .filter_map(|name| {
            let column = arguments.find_keyword(name)?;
            let range = ruff_python_ast::token::parenthesized_range(
                (&column.value).into(),
                column.into(),
                checker.tokens(),
            )
            .unwrap_or_else(|| column.value.range());
            Some((format!("\"{name}\""), checker.slice(range)))
        })
        .unzip();
    let table = format!(
        "Table(header=dict(values=[{}]), cells=dict(values=[{}]))",
        header.join(", "),
        cells.join(", ")
    );
    let callee = call.func.as_attribute_expr()?;
    if let PlotlyCall::GraphObjects(_) = target {
        let module = checker.slice(&*callee.value);
        let table = format!("{module}.{table}");
        return Some(Fix::unsafe_edit(Edit::range_replacement(
            table,
            call.range(),
        )));
    }
    // `df.plot.bar(...)` reads its columns from the data frame.
    plotly_path(checker, &callee.value)?;
    fix_with_graph_objects(
        checker,
        call.start(),
        Edit::range_replacement(format!("go.Figure(go.{table})"), call.range()),
    )
}

fn is_unconditional_in_scope(
    checker: &Checker<'_>,
    scope: ruff_python_semantic::ScopeId,
    stmt: &ruff_python_ast::Stmt,
) -> bool {
    match &checker.semantic().scopes[scope].kind {
        ruff_python_semantic::ScopeKind::Module => checker
            .module_body()
            .iter()
            .any(|s| s.range() == stmt.range()),
        ruff_python_semantic::ScopeKind::Function(f) => {
            f.body.iter().any(|s| s.range() == stmt.range())
        }
        ruff_python_semantic::ScopeKind::Class(c) => {
            c.body.iter().any(|s| s.range() == stmt.range())
        }
        _ => false,
    }
}

/// Fix the call with `figure`, and import `plotly.graph_objects` as `go` if no name `go` is bound.
/// `None` if the file uses `go` for something else, or if the import would not be live at `at`.
fn fix_with_graph_objects(
    checker: &Checker<'_>,
    at: ruff_text_size::TextSize,
    figure: Edit,
) -> Option<Fix> {
    let semantic = checker.semantic();
    if semantic
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let in_eager_scope = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Module | ruff_python_semantic::ScopeKind::Class(_)
    );
    let in_class_body = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Class(_)
    );
    let Some(id) = semantic.lookup_symbol("go").binding_id() else {
        let import = ensure_import(checker, "plotly.graph_objects", Some("go"));
        if in_eager_scope && import.as_ref().is_some_and(|e| e.start() > at) {
            return None;
        }
        return Some(Fix::unsafe_edits(figure, import));
    };
    let scope = semantic.binding(id).scope;
    let runs_later = |start: ruff_text_size::TextSize| {
        (scope == semantic.scope_id || in_class_body) && start > at
    };
    semantic.scopes[scope]
        .get_all("go")
        .all(|id| {
            let binding = semantic.binding(id);
            semantic.rebinding_scopes(id).is_none()
                && !runs_later(binding.start())
                && binding
                    .statement(semantic)
                    .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
                && binding.as_any_import().is_some_and(|import| {
                    matches!(
                        import.qualified_name().segments(),
                        ["plotly", "graph_objects" | "graph_objs"]
                    )
                })
        })
        .then(|| Fix::unsafe_edit(figure))
}
