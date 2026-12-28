use super::{any_loop_statement, previous_index, range_call, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, Operator, Stmt, StmtFor, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/sliding-window-loop",
    name: "sliding-window-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Compute reductions on sliding windows together.",
};

pub fn check(checker: &mut Checker<'_>, f: &StmtFor) {
    if !f.target.is_name_expr() || range_call(checker, f).is_none() {
        return;
    }
    let index = &*f.target;
    if any_loop_statement(&f.body, |stmt| {
        let Stmt::Assign(a) = stmt else { return false };
        matches!(&*a.targets,[Expr::Subscript(s)] if same(&s.slice,index)||previous_index(checker,&s.slice,index))
    }) && any_over_body(&f.body, |e| window(checker, e, index))
        && any_over_body(&f.body, reduction)
    {
        checker.report(&RULE,f.range(),"Build the windows with numpy.lib.stride_tricks.sliding_window_view and reduce them along axis=1.");
    }
}

fn reduction(e: &Expr) -> bool {
    let Expr::Call(c) = e else { return false };
    let name = match &*c.func {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => return false,
    };
    matches!(
        name,
        "mean"
            | "nanmean"
            | "std"
            | "nanstd"
            | "var"
            | "sum"
            | "nansum"
            | "median"
            | "vdot"
            | "dot"
            | "max"
            | "min"
    )
}

fn window(checker: &Checker<'_>, expr: &Expr, index: &Expr) -> bool {
    let Expr::Subscript(s) = expr else {
        return false;
    };
    let Expr::Slice(slice) = &*s.slice else {
        return false;
    };
    let (Some(lo), Some(hi), None) = (
        slice.lower.as_deref(),
        slice.upper.as_deref(),
        slice.step.as_deref(),
    ) else {
        return false;
    };
    let offset =
        |e: &Expr| matches!(e,Expr::BinOp(op) if op.op==Operator::Sub && same(&op.left,index));
    if same(hi, index) {
        return offset(lo);
    }
    let (Expr::BinOp(start), Expr::BinOp(end)) = (lo, hi) else {
        return false;
    };
    start.op == Operator::Add
        && end.op == Operator::Add
        && checker.slice(&*start.right) == "1"
        && checker.slice(&*end.right) == "1"
        && offset(&start.left)
        && same(&end.left, index)
}
