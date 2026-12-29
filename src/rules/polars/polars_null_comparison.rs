use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-null-comparison",
    name: "polars-null-comparison",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use is_null or is_not_null to test Polars values for nulls.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::polars::typed::{ELEMENT, instances, method_fix};
    use ruff_python_ast::{CmpOp, Expr, ExprCompare};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, cmp: &ExprCompare) {
        let Some((left, op, right)) = cmp.as_single() else {
            return;
        };
        let ((Expr::NoneLiteral(_), receiver) | (receiver, Expr::NoneLiteral(_))) = (left, right)
        else {
            return;
        };
        let method = match op {
            CmpOp::Eq => "is_null",
            CmpOp::NotEq => "is_not_null",
            _ => return,
        };
        let Some(evidence) = instances(checker, receiver, ELEMENT) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            cmp.range(),
            format!("Polars warns on comparisons with None. Use {method}() to test for nulls."),
        );
        diagnostic.evidence = evidence;
        diagnostic.fix = method_fix(checker, cmp, receiver, method);
        checker.emit(diagnostic);
    }
}
