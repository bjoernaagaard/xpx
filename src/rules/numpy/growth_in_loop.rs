use super::{numpy_attr, one_arg, same, suite, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    Expr, ExprCall, Stmt, StmtAssign,
    helpers::{any_over_body, any_over_expr},
};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/growth-in-loop",
    name: "growth-in-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid repeatedly copying an array to grow it in a loop.",
};

pub fn check<'a>(checker: &mut Checker<'a>, assign: &'a StmtAssign) {
    let [out] = assign.targets.as_slice() else {
        return;
    };
    if !matches!(out, Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_)) {
        return;
    }
    let Expr::Call(call) = &*assign.value else {
        return;
    };
    let Some(attr) = numpy_attr(checker, &call.func) else {
        return;
    };
    let name = attr.attr.as_str();
    if !matches!(
        name,
        "append"
            | "concatenate"
            | "vstack"
            | "hstack"
            | "row_stack"
            | "column_stack"
            | "dstack"
            | "stack"
    ) {
        return;
    }
    let Some(first) = call.arguments.find_positional(0) else {
        return;
    };
    let grows = match first {
        Expr::Tuple(t) => t.elts.iter().any(|e| same(e, out)),
        Expr::List(l) => l.elts.iter().any(|e| same(e, out)),
        e => name == "append" && same(e, out),
    };
    if !grows
        || any_over_expr(
            &assign.value,
            |e| matches!(e, Expr::Subscript(s) if same(&s.value, out)),
        )
    {
        return;
    }
    let mut stmts = checker.semantic().current_statements();
    let Some(stmt) = stmts.find(|s| matches!(s, Stmt::For(_) | Stmt::While(_))) else {
        return;
    };
    let body = match stmt {
        Stmt::For(f) if !any_over_expr(&f.target, |e| same(e, out)) => &f.body,
        Stmt::While(w) => &w.body,
        _ => return,
    };
    if any_over_body(body, |e| {
        !assign.range().contains_range(e.range()) && same(e, out)
    }) {
        return;
    }
    let fix = collapse(checker, stmt, stmts.next(), out, call);
    drop(stmts);
    checker.report_full(
        &RULE,
        RULE.severity,
        assign.range(),
        format!("Each {name} copies the accumulated array. Collect the pieces and concatenate once after the loop."),
        fix,
    );
}

fn collapse<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    parent: Option<&'a Stmt>,
    out: &Expr,
    call: &ExprCall,
) -> Option<ruff_diagnostics::Fix> {
    let Stmt::For(f) = stmt else { return None };
    if f.is_async
        || !f.orelse.is_empty()
        || !matches!(f.body.as_slice(), [Stmt::Assign(_)])
        || !f.target.is_name_expr()
        || !out.is_name_expr()
    {
        return None;
    }
    let attr = call.func.as_attribute_expr()?;
    if attr.attr.as_str() != "append"
        || call.arguments.len() != 2
        || !same(call.arguments.find_positional(0)?, out)
        || !same(call.arguments.find_positional(1)?, &f.target)
    {
        return None;
    }
    let Stmt::Assign(init) = suite(checker, stmt, parent)?.previous_sibling()? else {
        return None;
    };
    let constructor = init.value.as_call_expr()?;
    if !matches!(init.targets.as_slice(), [x] if same(x, out))
        || numpy_attr(checker, &constructor.func)?.attr.as_str() != "array"
        || !one_arg(constructor)?.as_list_expr()?.elts.is_empty()
        || matches!(
            &*f.iter,
            Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Generator(_)
        )
        || any_over_expr(&f.iter, |e| same(e, out))
    {
        return None;
    }
    let np = checker.slice(&*attr.value);
    let iter = if matches!(&*f.iter, Expr::Tuple(t) if !t.parenthesized) {
        format!("({})", checker.slice(&*f.iter))
    } else {
        checker.slice(&*f.iter).to_owned()
    };
    unsafe_replacement(
        checker,
        TextRange::new(init.start(), f.end()),
        format!("{} = {np}.concatenate({iter})", checker.slice(out)),
    )
}
