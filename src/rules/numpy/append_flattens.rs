use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::numpy_attr;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/append-flattens",
    name: "append-flattens",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Specify an axis when appending nested rows.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !matches!(call.arguments.len(), 2 | 3) || !call.arguments.keywords.is_empty() {
        return;
    }
    if let Some(Expr::List(rows)) = call.arguments.args.last()
        && matches!(rows.elts.first(), Some(Expr::List(_)))
        && numpy_attr(checker, &call.func).is_some()
    {
        checker.report(
            &RULE, call.range(),
            "Without axis, NumPy flattens both arrays. Pass axis=0 to add rows or axis=1 to add columns.",
        );
    }
}
