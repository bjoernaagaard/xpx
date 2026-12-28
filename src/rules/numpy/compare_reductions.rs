use ruff_python_ast::{CmpOp, Expr, ExprCompare};
use ruff_text_size::Ranged;

use super::{argument_range, numpy_attr, numpy_fix};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/compare-reductions",
    name: "compare-reductions",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare arrays directly instead of comparing their boolean reductions.",
};

pub fn check(checker: &mut Checker<'_>, comparison: &ExprCompare) {
    let ([CmpOp::Eq], [Expr::Call(left), Expr::Call(right)]) =
        (&*comparison.ops, &*comparison.operands)
    else {
        return;
    };
    let (Expr::Attribute(a), Expr::Attribute(b)) = (&*left.func, &*right.func) else {
        return;
    };
    if !matches!(a.attr.as_str(), "all" | "any") || a.attr.as_str() != b.attr.as_str() {
        return;
    }
    let (np, x, y) = match (left.arguments.len(), right.arguments.len()) {
        (0, 0) => (None, checker.slice(&*a.value), checker.slice(&*b.value)),
        (1, 1)
            if numpy_attr(checker, &left.func).is_some()
                && numpy_attr(checker, &right.func).is_some() =>
        {
            let (Some(x), Some(y)) = (
                left.arguments.find_positional(0),
                right.arguments.find_positional(0),
            ) else {
                return;
            };
            if x.is_generator_expr() || y.is_generator_expr() {
                return;
            }
            (
                Some(checker.slice(&*a.value)),
                checker.slice(argument_range(checker, x, &left.arguments)),
                checker.slice(argument_range(checker, y, &right.arguments)),
            )
        }
        _ => return,
    };
    let fix = numpy_fix(
        checker,
        comparison.range(),
        np,
        "",
        &format!("array_equal({x}, {y})"),
    );
    checker.report_full(
        &RULE, RULE.severity, comparison.range(),
        "Two different arrays can reduce to the same boolean. Compare the arrays with numpy.array_equal.",
        fix,
    );
}
