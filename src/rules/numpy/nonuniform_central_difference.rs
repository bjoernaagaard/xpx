use super::{numpy_attr, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprBinOp, Operator, Stmt, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/nonuniform-central-difference",
    name: "nonuniform-central-difference",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use numpy.gradient for central differences on an uneven grid.",
};

pub fn check(checker: &mut Checker<'_>, div: &ExprBinOp) {
    let (Expr::BinOp(sum), Expr::BinOp(scale)) = (&*div.left, &*div.right) else {
        return;
    };
    let (Expr::BinOp(a), Expr::BinOp(b)) = (&*sum.left, &*sum.right) else {
        return;
    };
    if sum.op != Operator::Add
        || scale.op != Operator::Add
        || a.op != Operator::Mult
        || b.op != Operator::Mult
        || !same(&a.left, &scale.left)
        || !same(&b.left, &scale.right)
    {
        return;
    }
    let Some(func) = checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_function_def_stmt)
    else {
        return;
    };
    if any_over_body(
        &func.body,
        |e| matches!(e,Expr::Call(c) if numpy_attr(checker,&c.func).is_some_and(|a|a.attr.as_str()=="diff")),
    ) {
        checker.report(&RULE,div.range(),"Use np.gradient(values, grid, axis=...) for spacing-weighted central differences and one-sided endpoints.");
    }
}
