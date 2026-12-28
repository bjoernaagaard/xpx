use super::same;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprBinOp, Operator, Stmt, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/manual-covariance",
    name: "manual-covariance",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use numpy.cov for a scaled cross product of centered columns.",
};

pub fn check<'a>(checker: &mut Checker<'a>, div: &'a ExprBinOp) {
    let (Expr::BinOp(product), Expr::BinOp(scale)) = (&*div.left, &*div.right) else {
        return;
    };
    let Expr::Attribute(t) = &*product.left else {
        return;
    };
    if product.op != Operator::MatMult
        || scale.op != Operator::Sub
        || t.attr.as_str() != "T"
        || !same(&t.value, &product.right)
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
    if !checker.all_assignments_match(&product.right, |value| {
        func.range().contains_range(value.range())
            && matches!(value,Expr::BinOp(b) if b.op==Operator::Sub)
    }) {
        return;
    }
    if any_over_body(&func.body, |e| {
        matches!(e,Expr::Call(c) if match &*c.func {
            Expr::Name(n)=>n.id=="mean",
            Expr::Attribute(a)=>a.attr.as_str()=="mean",
            _=>false,
        })
    }) {
        checker.report(&RULE,div.range(),format!("Compute the covariance from uncentered data with np.cov(x, rowvar=False, ddof={}).",checker.slice(&*scale.right)));
    }
}
