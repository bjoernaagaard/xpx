use ruff_python_ast::{Expr, ExprContext, ExprSubscript, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/dense-identity-row",
    name: "dense-identity-row",
    pack: Pack::Numpy,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Avoid retaining a square identity matrix for one row.",
};

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    if sub.ctx != ExprContext::Load {
        return;
    }
    let index = match sub.slice.as_ref() {
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub) => {
            &*unary.operand
        }
        index => index,
    };
    if !matches!(index, Expr::NumberLiteral(n) if matches!(n.value, Number::Int(_))) {
        return;
    }
    let Expr::Call(call) = sub.value.as_ref() else {
        return;
    };
    if !matches!(
        call.arguments.args.as_slice(),
        [
            Expr::Name(_)
                | Expr::Attribute(_)
                | Expr::Subscript(_)
                | Expr::Call(_)
                | Expr::BinOp(_)
        ]
    ) || call.arguments.keywords.len() > 1
        || call
            .arguments
            .keywords
            .iter()
            .any(|kw| kw.arg.as_ref().is_none_or(|arg| arg.as_str() != "dtype"))
        || !checker.resolves_unambiguously_to_module(&call.func, "numpy")
        || !checker
            .semantic()
            .resolve_qualified_name(&call.func)
            .is_some_and(|name| matches!(name.segments(), ["numpy", "eye" | "identity"]))
    {
        return;
    }
    checker.report(
        &RULE,
        sub.range(),
        "This row keeps an entire identity matrix alive. For large widths, consider whether the allocation is necessary.",
    );
}
