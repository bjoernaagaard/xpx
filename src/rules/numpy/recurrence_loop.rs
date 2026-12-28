use super::{has_comment, numpy_attr, numpy_fix, one_arg, previous_index, range_call, same, suite};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprSubscript, Operator, Stmt, StmtFor, helpers::any_over_expr};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/recurrence-loop",
    name: "recurrence-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a cumulative sum or linear filter for a recurrence.",
};

pub fn check(checker: &mut Checker<'_>, f: &StmtFor) {
    if !f.target.is_name_expr() || range_call(checker, f).is_none() {
        return;
    }
    for stmt in &f.body {
        let Stmt::Assign(a) = stmt else { continue };
        let [Expr::Subscript(out)] = a.targets.as_slice() else {
            continue;
        };
        if same(&out.slice, &f.target) && any_over_expr(&a.value, |e| prior(checker, e, out)) {
            let fix = vectorize(checker, f, out, &a.value);
            checker.report_full(&RULE,RULE.severity,f.range(),"Each step reads the previous result. Use numpy.cumsum for a running total or scipy.signal.lfilter for a linear recurrence.",fix);
            break;
        }
    }
}
fn prior(checker: &Checker<'_>, expr: &Expr, out: &ExprSubscript) -> bool {
    matches!(expr,Expr::Subscript(s) if same(&s.value,&out.value) && previous_index(checker,&s.slice,&out.slice))
}
fn vectorize(checker: &Checker<'_>, f: &StmtFor, out: &ExprSubscript, rhs: &Expr) -> Option<Fix> {
    let iter = range_call(checker, f)?;
    let [start, end] = iter.arguments.args.as_ref() else {
        return None;
    };
    if checker.slice(start) != "1"
        || !iter.arguments.keywords.is_empty()
        || f.body.len() != 1
        || f.is_async
        || !f.orelse.is_empty()
    {
        return None;
    }
    let name = out.value.as_name_expr()?.id.as_str();
    let add = rhs.as_bin_op_expr()?;
    if add.op != Operator::Add {
        return None;
    }
    if prior(checker, &add.left, out) {
        let input = add.right.as_subscript_expr()?;
        let values = input.value.as_name_expr()?.id.as_str();
        if !same(&input.slice, &f.target)
            || values == name
            || !matches!(
                end,
                Expr::NumberLiteral(_) | Expr::Name(_) | Expr::Attribute(_)
            )
        {
            return None;
        }
        let stop = checker.slice(end);
        return numpy_fix(
            checker,
            f.range(),
            None,
            &format!("{name}[1:{stop}] = {name}[0] + "),
            &format!("cumsum({values}[1:{stop}])"),
        );
    }
    let left = add.left.as_bin_op_expr()?;
    let step = left.right.as_bin_op_expr()?;
    let noise = add.right.as_bin_op_expr()?;
    let call = noise.right.as_call_expr()?;
    let draw = call.func.as_attribute_expr()?;
    let limit = end.as_bin_op_expr()?;
    if left.op != Operator::Add
        || step.op != Operator::Mult
        || noise.op != Operator::Mult
        || !prior(checker, &step.right, out)
        || draw.attr.as_str() != "standard_normal"
        || !call.arguments.is_empty()
        || limit.op != Operator::Add
        || checker.slice(&*limit.right) != "1"
    {
        return None;
    }
    let days = limit.left.as_name_expr()?.id.as_str();
    let slope = step.left.as_name_expr()?.id.as_str();
    let intercept = left.left.as_name_expr()?.id.as_str();
    let sd = noise.left.as_name_expr()?.id.as_str();
    let rng = draw.value.as_name_expr()?.id.as_str();
    let sem = checker.semantic();
    let stmt = sem.current_statement();
    let siblings = suite(checker, stmt, sem.current_statement_parent())?;
    let [.., Stmt::Assign(init), Stmt::Assign(seed)] =
        &siblings[..siblings.partition_point(|s| s.start() < stmt.start())]
    else {
        return None;
    };
    let empty = init.value.as_call_expr()?;
    let func = numpy_attr(checker, &empty.func)?;
    if !matches!(&*init.targets,[target] if same(target,&out.value))
        || func.attr.as_str() != "empty"
        || !same(one_arg(empty)?, end)
        || !matches!(&*seed.targets,[Expr::Subscript(s)] if same(&s.value,&out.value)&&checker.slice(&*s.slice)=="0")
        || !sem.is_available("shocks")
        || !sem.is_available("later")
        || !scipy_signal_usable(checker)
    {
        return None;
    }
    let first = seed.value.as_name_expr()?.id.as_str();
    let range = TextRange::new(init.start(), f.end());
    if has_comment(checker, range) {
        return None;
    }
    let np = checker.slice(&*func.value);
    let indent = indentation_at_offset(init.start(), checker.source())?;
    let nl = checker.stylist().line_ending().as_str();
    let text = format!(
        "shocks = {intercept} + {sd} * {rng}.standard_normal({days}){nl}{indent}later, _ = scipy.signal.lfilter([1.0], [1.0, -{slope}], shocks, zi=[{slope} * {first}]){nl}{indent}{name} = {np}.concatenate([[{first}], later])"
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement(text, range),
        crate::edits::ensure_import(checker, "scipy.signal", None),
    ))
}

fn scipy_signal_usable(checker: &Checker<'_>) -> bool {
    use ruff_python_semantic::Imported;
    let sem = checker.semantic();
    if sem.is_available("scipy") {
        return true;
    }
    let Some(bid) = sem.lookup_symbol("scipy").binding_id() else {
        return false;
    };
    let binding = sem.binding(bid);
    !sem.scopes[binding.scope].uses_star_imports()
        && sem.rebinding_scopes(bid).is_none()
        && sem.scopes[binding.scope].get_all("scipy").count() == 1
        && binding
            .as_any_import()
            .is_some_and(|imp| imp.qualified_name().segments() == ["scipy", "signal"])
}
