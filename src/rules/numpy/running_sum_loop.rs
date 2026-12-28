use super::{any_loop_statement, previous_index, range_call, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, Operator, Stmt, StmtFor, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/running-sum-loop",
    name: "running-sum-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Compute running totals with numpy.cumsum.",
};

pub fn check(checker: &mut Checker<'_>, f: &StmtFor) {
    if !f.target.is_name_expr()
        || range_call(checker, f).is_none()
        || !any_over_expr(
            &f.iter,
            |e| matches!(e,Expr::Attribute(a) if matches!(a.attr.as_str(),"shape"|"size")),
        )
    {
        return;
    }
    if any_loop_statement(&f.body, |stmt| {
        let Stmt::AugAssign(a) = stmt else {
            return false;
        };
        a.op == Operator::Add
            && a.target.is_name_expr()
            && matches!(&*a.value,Expr::Subscript(s) if same(&s.slice,&f.target))
    }) {
        checker.report(
            &RULE,
            f.range(),
            "Use numpy.cumsum to compute every running total in one call.",
        );
    }
    if any_loop_statement(&f.body, |stmt| column_step(checker, stmt, &f.target)) {
        checker.report(
            &RULE,
            f.range(),
            "Compute the increments together and apply numpy.cumsum along the column axis.",
        );
    }
}

fn column(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let s = expr.as_subscript_expr()?;
    let [Expr::Slice(slice), index] = s.slice.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    (slice.lower.is_none() && slice.upper.is_none() && slice.step.is_none())
        .then_some((&s.value, index))
}

fn column_step(checker: &Checker<'_>, stmt: &Stmt, index: &Expr) -> bool {
    let Stmt::Assign(a) = stmt else { return false };
    let [target] = a.targets.as_slice() else {
        return false;
    };
    let Expr::BinOp(op) = &*a.value else {
        return false;
    };
    let (Some((out, t)), Some((prev, i))) = (column(target), column(&op.left)) else {
        return false;
    };
    op.op == Operator::Add && same(index, t) && same(out, prev) && previous_index(checker, i, index)
}
