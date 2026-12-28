use super::{equality, numpy_call, same, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprBinOp, Operator};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/manual-precision",
    name: "manual-precision",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use per-class precision or recall instead of manual counts.",
};

pub fn check(checker: &mut Checker<'_>, ratio: &ExprBinOp) {
    let Expr::Call(count) = &*ratio.left else {
        return;
    };
    let Some(Expr::BinOp(mask)) = single_arg(count) else {
        return;
    };
    if mask.op != Operator::BitAnd {
        return;
    }
    let (Some((_, left)), Some((_, right))) = (equality(&mask.left), equality(&mask.right)) else {
        return;
    };
    if same(left, right)
        && (numpy_call(checker, count, "count_nonzero") || numpy_call(checker, count, "sum"))
    {
        checker.report(
            &RULE,
            ratio.range(),
            "Use precision_score with average=None for per-class precision, or recall_score when the denominator counts true labels.",
        );
    }
}
