use super::{numpy_attr, one_arg, same, suite, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, Stmt, StmtFor};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/slice-fill-loop",
    name: "slice-fill-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fill successive suffixes using searchsorted on sorted starts.",
};

pub fn check(checker: &mut Checker<'_>, f: &StmtFor) {
    let [Stmt::Assign(a)] = f.body.as_slice() else {
        return;
    };
    let [Expr::Subscript(out)] = a.targets.as_slice() else {
        return;
    };
    let Expr::Slice(slice) = &*out.slice else {
        return;
    };
    let Some(Expr::Name(start)) = slice.lower.as_deref() else {
        return;
    };
    if slice.upper.is_some() || slice.step.is_some() || !start.id.is_ascii() {
        return;
    }
    let fix = searchsorted(checker, f, start.id.as_str(), &out.value, &a.value);
    checker.report_full(&RULE,RULE.severity,f.range(),"For sorted starts, use numpy.searchsorted with side='right' to find the last fill for each position.",fix);
}

fn searchsorted(
    checker: &Checker<'_>,
    f: &StmtFor,
    start: &str,
    out: &Expr,
    rhs: &Expr,
) -> Option<ruff_diagnostics::Fix> {
    let sem = checker.semantic();
    let iter = f.iter.as_call_expr()?;
    if f.is_async
        || !f.orelse.is_empty()
        || !sem.match_builtin_expr(&iter.func, "zip")
        || !sem.is_available("step")
    {
        return None;
    }
    let [left, right] = f.target.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    let [Expr::Name(starts), Expr::Name(edges)] = iter.arguments.args.as_ref() else {
        return None;
    };
    let src = rhs.as_subscript_expr()?;
    if left.as_name_expr()?.id != start
        || !same(&src.slice, right)
        || !right.is_name_expr()
        || !iter
            .arguments
            .keywords
            .iter()
            .all(|k| k.arg.as_deref() == Some("strict"))
    {
        return None;
    }
    let stmt = sem.current_statement();
    let init = suite(checker, stmt, sem.current_statement_parent())?
        .previous_sibling()?
        .as_assign_stmt()?;
    let zeros = init.value.as_call_expr()?;
    let func = numpy_attr(checker, &zeros.func)?;
    if !matches!(&*init.targets,[target] if same(target,out))
        || func.attr.as_str() != "zeros_like"
        || !same(one_arg(zeros)?, &src.value)
    {
        return None;
    }
    let np = checker.slice(&*func.value);
    let line = src.value.as_name_expr()?.id.as_str();
    let name = out.as_name_expr()?.id.as_str();
    let indent = indentation_at_offset(init.start(), checker.source())?;
    let nl = checker.stylist().line_ending().as_str();
    let text = format!(
        "step = {np}.searchsorted({}, {np}.arange({line}.size), side=\"right\") - 1{nl}{indent}{name} = {np}.where(step >= 0, {line}[{}[{np}.maximum(step, 0)]], 0.0)",
        starts.id, edges.id
    );
    unsafe_replacement(checker, TextRange::new(init.start(), f.end()), text)
}
