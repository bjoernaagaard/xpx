use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-expr-mask-precedence",
    name: "polars-expr-mask-precedence",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Parenthesize Polars comparisons before combining masks.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{expression_edit, range_in_parent};
    use crate::rules::polars::typed::{comparison_evidence, mask_operator};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::ExprCompare;
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, cmp: &ExprCompare) {
        let [_, middle @ .., _] = &*cmp.operands else {
            return;
        };
        let Some(bin) = middle.iter().find_map(|operand| {
            mask_operator(operand)
                .filter(|bin| range_in_parent(checker, operand, cmp.into()) == bin.range())
        }) else {
            return;
        };
        let Some(evidence) = comparison_evidence(checker, cmp) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            cmp.range(),
            "This chained comparison tests the truth of a Polars mask. Parenthesize each comparison before combining them.",
        );
        diagnostic.evidence = evidence;
        if let [first, _, last] = &*cmp.operands
            && let [op1, op2] = &*cmp.ops
            // Several ungrouped mask operators leave the intended split ambiguous.
            && [&*bin.left, &*bin.right].iter().all(|side| {
                mask_operator(side).is_none() || range_in_parent(checker, side, bin.into()) != side.range()
            })
            && !checker.indexer().comment_ranges().intersects(cmp.range())
        {
            let a = checker.slice(range_in_parent(checker, first, cmp.into()));
            let b = checker.slice(range_in_parent(checker, &bin.left, bin.into()));
            let c = checker.slice(range_in_parent(checker, &bin.right, bin.into()));
            let d = checker.slice(range_in_parent(checker, last, cmp.into()));
            let replacement = format!(
                "({a} {} {b}) {} ({c} {} {d})",
                op1.as_str(),
                bin.op.as_str(),
                op2.as_str()
            );
            diagnostic.fix = Some(Fix::unsafe_edit(expression_edit(
                checker,
                cmp.range(),
                replacement,
            )));
        }
        checker.emit(diagnostic);
    }
}
