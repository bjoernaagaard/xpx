use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-mixed-dtype-arithmetic",
    name: "polars-mixed-dtype-arithmetic",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Avoid arithmetic between strings and numbers in Polars Series.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Evidence;
    use crate::rules::polars::typed::{
        LiteralKind, instances, literal_series, scalar, targets_since,
    };
    use ruff_python_ast::{Expr, ExprBinOp, Operator};
    use ruff_text_size::Ranged;

    fn operand(checker: &Checker<'_>, expr: &Expr) -> Option<(LiteralKind, Vec<Evidence>)> {
        if let Some(kind) = scalar(expr) {
            return Some((kind, Vec::new()));
        }
        Some((
            literal_series(checker, expr)?,
            instances(checker, expr, &["Series"])?,
        ))
    }

    pub fn check(checker: &mut Checker<'_>, bin: &ExprBinOp) {
        if !(bin.left.is_call_expr() || bin.right.is_call_expr())
            || (bin.op == Operator::Mod && bin.left.is_string_literal_expr())
            || !targets_since(checker, &[2, 1])
        {
            return;
        }
        let Some((left, mut evidence)) = operand(checker, &bin.left) else {
            return;
        };
        let Some((right, other)) = operand(checker, &bin.right) else {
            return;
        };
        if (left == LiteralKind::Text) == (right == LiteralKind::Text) {
            return;
        }
        evidence.extend(other);
        let mut diagnostic = checker.diagnostic(
            &RULE,
            bin.range(),
            "Polars rejects string and numeric Series arithmetic. Cast the strings explicitly or use string concatenation for text.",
        );
        diagnostic.evidence = evidence;
        checker.emit_variant(diagnostic, RULE.since("2.1"));
    }
}
