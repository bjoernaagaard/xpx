use std::cell::Cell;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_body, any_over_expr, any_over_stmt};
use ruff_python_ast::{Expr, ExprCall, ExprName, Number, Stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/forecast-per-origin",
    name: "forecast-per-origin",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call `forecast` once with `start` instead of once per origin.",
};

/// Variable that the fix binds to the single forecast.
const FORECASTS: &str = "origin_forecasts";

/// A `for` statement or comprehension that steps `start` through `range(...)`.
#[derive(Clone, Copy)]
struct OriginLoop<'a> {
    /// The statement that a hoisted forecast has to precede.
    anchor: &'a Stmt,
    range_call: &'a ExprCall,
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(start) = call.arguments.find_keyword("start") else {
        return;
    };
    let Expr::Name(origin) = &start.value else {
        return;
    };
    let reads_origin =
        |expr: &Expr| any_over_expr(expr, |e| matches!(e, Expr::Name(n) if n.id == origin.id));
    if reads_origin(receiver)
        || call.arguments.args.iter().any(reads_origin)
        || call
            .arguments
            .keywords
            .iter()
            .any(|kw| !std::ptr::eq(kw, start) && reads_origin(&kw.value))
    {
        return;
    }
    let Some(origin_loop) = find_origin_loop(checker, call, origin) else {
        return;
    };
    let message = format!(
        "This calls forecast once for each value of {}. One call with start set to the first origin returns a row for every origin with the same values. On arch 9.0.0, 200 origins took 0.106 seconds in a loop and 0.0005 seconds in one call.",
        origin.id,
    );
    let fix = hoist_fix(checker, call, origin, origin_loop);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Find the enclosing loop over `range(...)` that binds `origin` in the same scope and fits nothing.
fn find_origin_loop<'a>(
    checker: &Checker<'a>,
    call: &ExprCall,
    origin: &ExprName,
) -> Option<OriginLoop<'a>> {
    let semantic = checker.semantic();
    if !semantic.has_builtin_binding("range") {
        return None;
    }
    let origin_binding_range = semantic
        .resolve_name(origin)
        .map(|bid| semantic.binding(bid).range());
    let is_origin = |target: &Expr| {
        matches!(target, Expr::Name(name) if name.id == origin.id
            && origin_binding_range.is_none_or(|r| r == name.range()))
    };

    for expr in semantic.current_expressions() {
        if expr.is_lambda_expr() {
            return None;
        }
        let generators = match expr {
            Expr::ListComp(comp) => &comp.generators[..],
            Expr::SetComp(comp) => &comp.generators[..],
            Expr::DictComp(comp) => &comp.generators[..],
            Expr::Generator(comp) => &comp.generators[..],
            _ => continue,
        };
        if let Some(range_call) = generators
            .iter()
            .filter(|generator| is_origin(&generator.target))
            .find_map(|generator| as_range_call(&generator.iter))
            && !any_over_expr(expr, is_fit_call)
        {
            return Some(OriginLoop {
                anchor: semantic.current_statement(),
                range_call,
            });
        }
    }
    for stmt in semantic.current_statements() {
        if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            break;
        }
        let Stmt::For(for_stmt) = stmt else {
            continue;
        };
        let in_body = for_stmt
            .body
            .iter()
            .any(|s| s.range().contains_range(call.range()));
        if !in_body {
            continue;
        }
        if is_origin(&for_stmt.target) {
            let range_call = as_range_call(&for_stmt.iter)?;
            return (!any_over_stmt(stmt, is_fit_call)).then_some(OriginLoop {
                anchor: stmt,
                range_call,
            });
        }
    }
    None
}

fn as_range_call(expr: &Expr) -> Option<&ExprCall> {
    match expr {
        Expr::Call(call) if matches!(call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "range") => {
            Some(call)
        }
        _ => None,
    }
}

fn is_fit_call(expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call)
        if matches!(call.func.as_ref(), Expr::Attribute(func) if matches!(func.attr.as_str(), "fit" | "fix")))
}

fn has_impure_call(expr: &Expr) -> bool {
    any_over_expr(expr, |e| {
        matches!(e, Expr::Call(call)
            if !matches!(call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "len"))
    })
}

/// Move one forecast before the loop, and read the row of each origin from it.
///
/// `rows.append(res.forecast(start=i).variance.iloc[0])` in a loop over `range(first, last)` becomes
/// `rows.append(origin_forecasts.variance.iloc[i - first])`, so the loop keeps its result.
fn hoist_fix<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    origin: &ExprName,
    origin_loop: OriginLoop<'a>,
) -> Option<Fix> {
    let row = first_row_index(checker)?;
    let range_arguments = &origin_loop.range_call.arguments;
    let first = match &*range_arguments.args {
        [Expr::Starred(_), ..] | [_, Expr::Starred(_)] => return None,
        [_] => None,
        [first, _] => Some(first),
        _ => return None,
    };
    if !range_arguments.keywords.is_empty()
        || first.is_some_and(has_impure_call)
        || call
            .arguments
            .find_keyword("reindex")
            .is_some_and(|kw| !matches!(&kw.value, Expr::BooleanLiteral(lit) if !lit.value))
        || checker
            .semantic()
            .current_expressions()
            .any(Expr::is_generator_expr)
        || !can_hoist(checker, call, origin, first, origin_loop.anchor)
    {
        return None;
    }

    let source = checker.source();
    let first_source = first.map_or("0", |first| checker.slice(first));
    let row_source = match first {
        None => origin.id.to_string(),
        Some(
            Expr::Name(_)
            | Expr::NumberLiteral(_)
            | Expr::Attribute(_)
            | Expr::Call(_)
            | Expr::Subscript(_),
        ) => format!("{} - {first_source}", origin.id),
        Some(_) => format!("{} - ({first_source})", origin.id),
    };
    let start = &call.arguments.find_keyword("start")?.value;
    let hoisted_expr = format!(
        "{}{first_source}{}",
        &source[TextRange::new(call.start(), start.start())],
        &source[TextRange::new(start.end(), call.end())],
    );
    let rhs = if hoisted_expr.contains(['\n', '\r']) {
        format!("({hoisted_expr})")
    } else {
        hoisted_expr
    };
    let hoisted = format!(
        "{FORECASTS} = {rhs}{}{}",
        checker.stylist().line_ending().as_str(),
        own_line_indentation(checker, origin_loop.anchor)?,
    );
    Some(Fix::unsafe_edits(
        Edit::insertion(hoisted, origin_loop.anchor.start()),
        [
            Edit::range_replacement(FORECASTS.to_string(), call.range()),
            Edit::range_replacement(row_source, row),
        ],
    ))
}

/// The range of `0` in `<call>.variance.iloc[0]` or `<call>.variance.iloc[0, k]`.
fn first_row_index(checker: &Checker<'_>) -> Option<TextRange> {
    let mut parents = checker.semantic().current_expressions().skip(1);
    let is_frame = matches!(parents.next()?, Expr::Attribute(attr)
        if matches!(attr.attr.as_str(), "variance" | "residual_variance" | "mean"));
    let is_iloc = matches!(parents.next()?, Expr::Attribute(attr) if attr.attr.as_str() == "iloc");
    let Expr::Subscript(subscript) = parents.next()? else {
        return None;
    };
    if !is_frame || !is_iloc {
        return None;
    }
    let row = match subscript.slice.as_ref() {
        Expr::Tuple(tuple) => tuple.elts.first()?,
        index => index,
    };
    let is_zero = matches!(row, Expr::NumberLiteral(number)
        if matches!(&number.value, Number::Int(value) if value.as_i64() == Some(0)));
    is_zero.then(|| row.range())
}

/// Returns `true` if the hoisted call reads nothing that `anchor` binds and no other forecast can
/// compete for the new variable.
fn can_hoist(
    checker: &Checker<'_>,
    call: &ExprCall,
    origin: &ExprName,
    first: Option<&Expr>,
    anchor: &Stmt,
) -> bool {
    let is_forecasts = |expr: &Expr| matches!(expr, Expr::Name(name) if name.id == *FORECASTS);
    if checker
        .semantic()
        .current_expressions()
        .any(Expr::is_lambda_expr)
        || checker.has_non_assign_binding_in_module(FORECASTS)
        || any_over_body(checker.module_body(), is_forecasts)
    {
        return false;
    }

    let mut bound = FxHashSet::default();
    let forecasts = Cell::new(0usize);
    any_over_stmt(anchor, |expr| {
        match expr {
            Expr::Name(name) if name.ctx.is_store() => {
                bound.insert(name.id.clone());
            }
            Expr::Attribute(attr) if attr.attr.as_str() == "forecast" => {
                forecasts.set(forecasts.get() + 1);
            }
            _ => {}
        }
        false
    });
    let reads_bound = |expr: &Expr| {
        any_over_expr(
            expr,
            |e| matches!(e, Expr::Name(name) if name.id != origin.id && bound.contains(&name.id)),
        )
    };
    forecasts.get() == 1
        && !reads_bound(&call.func)
        && !call.arguments.args.iter().any(reads_bound)
        && !call
            .arguments
            .keywords
            .iter()
            .any(|kw| reads_bound(&kw.value))
        && !first.is_some_and(|first| {
            any_over_expr(
                first,
                |e| matches!(e, Expr::Name(name) if bound.contains(&name.id)),
            )
        })
}
