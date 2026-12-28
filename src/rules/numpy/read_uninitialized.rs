use super::{numpy_attr, numpy_nan, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/read-uninitialized",
    name: "read-uninitialized",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Initialize arrays before computing with their values.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(func) = numpy_attr(checker, &call.func) else {
        return;
    };
    let zero = |e: &Expr| checker.slice(e) == "0";
    if call
        .arguments
        .find_positional(0)
        .is_some_and(|e| zero(e) || matches!(e,Expr::Tuple(t) if t.elts.iter().any(zero)))
    {
        return;
    }
    {
        let mut parents = checker.semantic().current_expressions().skip(1);
        match parents.next() {
            Some(Expr::BinOp(op))
                if op.op == Operator::Mult
                    && (numpy_nan(checker, &op.left).is_some()
                        || numpy_nan(checker, &op.right).is_some()) =>
            {
                return;
            }
            Some(Expr::BinOp(_) | Expr::Compare(_)) => {}
            Some(Expr::Attribute(a))
                if matches!(
                    a.attr.as_str(),
                    "sum"
                        | "mean"
                        | "max"
                        | "min"
                        | "prod"
                        | "std"
                        | "var"
                        | "any"
                        | "all"
                        | "cumsum"
                        | "argmax"
                        | "argmin"
                        | "tolist"
                        | "item"
                ) && matches!(parents.next(),Some(Expr::Call(c)) if c.func.range()==a.range()) => {}
            _ => return,
        }
    }
    let replacement = if name == "empty" {
        "zeros"
    } else {
        "zeros_like"
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "{name} leaves values uninitialized. Use {replacement} before computing with them."
        ),
        unsafe_replacement(checker, &func.attr, replacement.to_owned()),
    );
}
