use super::{method, numpy_call, same, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Operator, Stmt,
    helpers::{any_over_body, any_over_expr},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/predict-per-row",
    name: "predict-per-row",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Predict all rows at once to avoid repeated input validation.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(arg) = call.arguments.args.first() else {
        return;
    };
    let Some((row, data)) = row_source(checker, arg) else {
        return;
    };
    let Expr::Name(name) = row else { return };
    let message = "Each prediction validates a single row. Call the model once on all rows.";
    if let Some((range, fix)) = batch(checker, call, row) {
        checker.report_full(&RULE, RULE.severity, range, message, fix);
        return;
    }
    let binds = |target: &Expr| any_over_expr(target, |e| same(e, row));
    let local = checker.semantic().current_expressions().any(|e| {
        let generators = match e {
            Expr::Lambda(l) => return l.parameters.as_ref().is_some_and(|p| p.includes(&name.id)),
            Expr::ListComp(c) => &c.generators,
            Expr::Generator(c) => &c.generators,
            _ => return false,
        };
        generators
            .iter()
            .any(|g| binds(&g.target) && !g.iter.range().contains_range(call.range()))
    });
    let in_for = checker.in_loop()
        && checker
            .semantic()
            .current_statements()
            .take_while(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
            .any(|s| {
                let Stmt::For(f) = s else { return false };
                f.body
                    .iter()
                    .any(|b| b.range().contains_range(call.range()))
                    && binds(&f.target)
                    && !data.is_some_and(|x| {
                        any_over_body(&f.body, |e| {
                            matches!(e, Expr::Subscript(sub) if sub.ctx.is_store() && same(base_container(&sub.value), x))
                        })
                    })
            });
    if local || in_for {
        checker.report(&RULE, call.range(), message);
    }
}

fn base_container(mut expr: &Expr) -> &Expr {
    loop {
        match expr {
            Expr::Subscript(sub) => expr = &sub.value,
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "iloc" | "loc") => {
                expr = &attr.value;
            }
            _ => return expr,
        }
    }
}

fn single_item(expr: &Expr) -> Option<&Expr> {
    let [item] = expr.as_list_expr()?.elts.as_slice() else {
        return None;
    };
    Some(item)
}

fn row_source<'a>(checker: &Checker<'_>, arg: &'a Expr) -> Option<(&'a Expr, Option<&'a Expr>)> {
    if let Some(item) = single_item(arg) {
        return indexed(item);
    }
    match arg {
        Expr::Subscript(sub) => {
            let data = iloc(&sub.value);
            if let Some(index) = single_item(&sub.slice) {
                return Some((index, Some(data?)));
            }
            let slice = sub.slice.as_slice_expr()?;
            let start = slice.lower.as_deref()?;
            let end = slice.upper.as_deref()?.as_bin_op_expr()?;
            (slice.step.is_none()
                && end.op == Operator::Add
                && same(start, &end.left)
                && checker.slice(&*end.right) == "1")
                .then_some((start, Some(data.unwrap_or(&sub.value))))
        }
        Expr::Attribute(a) if a.attr.as_str() == "T" => {
            Some((empty_method(&a.value, "to_frame")?, None))
        }
        Expr::Call(c) if numpy_call(checker, c, "array") => {
            Some((single_item(single_arg(c)?)?, None))
        }
        Expr::Call(c) if method(c) == Some("reshape") => {
            let [one, rest] = &*c.arguments.args else {
                return None;
            };
            if !c.arguments.keywords.is_empty()
                || checker.slice(one) != "1"
                || checker.slice(rest) != "-1"
            {
                return None;
            }
            let base = &*c.func.as_attribute_expr()?.value;
            if let Expr::Call(array) = base
                && numpy_call(checker, array, "array")
            {
                return Some((single_arg(array)?, None));
            }
            let row = match base {
                Expr::Attribute(a) if a.attr.as_str() == "values" => &*a.value,
                _ => empty_method(base, "to_numpy").unwrap_or(base),
            };
            indexed(row)
        }
        _ => None,
    }
}

fn indexed(row: &Expr) -> Option<(&Expr, Option<&Expr>)> {
    match row {
        Expr::Subscript(sub) => Some((&sub.slice, Some(iloc(&sub.value).unwrap_or(&sub.value)))),
        Expr::Name(_) => Some((row, None)),
        _ => None,
    }
}

fn iloc(expr: &Expr) -> Option<&Expr> {
    let a = expr.as_attribute_expr()?;
    (a.attr.as_str() == "iloc").then_some(&a.value)
}

fn empty_method<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let attr = call.func.as_attribute_expr()?;
    (attr.attr.as_str() == name && call.arguments.is_empty()).then_some(&attr.value)
}

fn batch(
    checker: &Checker<'_>,
    call: &ExprCall,
    row: &Expr,
) -> Option<(ruff_text_size::TextRange, Option<Fix>)> {
    if let (Some(Expr::Subscript(sub)), Some(Expr::ListComp(comp))) = (
        checker.semantic().current_expression_parent(),
        checker.semantic().current_expressions().nth(2),
    ) && sub.value.range() == call.range()
        && checker.slice(&*sub.slice) == "0"
        && comp.elt.range() == sub.range()
        && let [generator] = comp.generators.as_slice()
        && !generator.is_async
        && generator.ifs.is_empty()
        && single_arg(call)
            .and_then(single_item)
            .is_some_and(|item| same(item, &generator.target))
        && generator.target.is_name_expr()
    {
        let fix = (!checker.indexer().comment_ranges().intersects(comp.range())
            && !any_over_expr(&call.func, |e| same(e, row))
            && !matches!(
                generator.iter,
                Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Named(_)
            ))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                format!(
                    "{}({}).tolist()",
                    checker.slice(&*call.func),
                    checker.slice(&generator.iter)
                ),
                comp.range(),
            ))
        });
        return Some((comp.range(), fix));
    }
    None
}
