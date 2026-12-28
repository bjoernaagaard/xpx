use ruff_python_ast::{AnyNodeRef, Expr, ExprBinOp, ExprCompare, Operator};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_value_comparison, range_in_parent, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/mask-precedence",
    name: "mask-precedence",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Put each comparison in parentheses, because `&` and `|` bind tighter.",
};

/// Check `df["a"] > 1 & df["b"] < 3`.
pub fn check<'a>(checker: &mut Checker<'a>, compare: &'a ExprCompare) {
    if !checker.is_rule_enabled(&RULE)
        || !compare.ops.iter().copied().all(is_value_comparison)
        // `flags & 4 == 0` compares the masked value.
        || !compare
            .operands
            .iter()
            .skip(1)
            .any(|operand| bare_mask(checker, operand, compare.into()).is_some())
    {
        return;
    }
    let fix = replacement(checker, compare.range(), split(checker, compare));
    checker.report_full(
        &RULE,
        RULE.severity,
        compare.range(),
        "The & and | operators bind tighter than comparisons, so this compares against a combined \
         value. Put each comparison in parentheses, as in (df[\"a\"] > 1) & (df[\"b\"] < 3).",
        fix,
    );
}

/// `left & right` or `left | right` without parentheses of its own.
fn bare_mask<'a>(
    checker: &Checker<'_>,
    expr: &'a Expr,
    parent: AnyNodeRef<'_>,
) -> Option<&'a ExprBinOp> {
    let binary = expr.as_bin_op_expr()?;
    (matches!(binary.op, Operator::BitAnd | Operator::BitOr)
        && range_in_parent(checker, expr, parent) == expr.range())
    .then_some(binary)
}

/// `(df["a"] > 1) & (df["b"] < 3)`.
fn split(checker: &Checker<'_>, compare: &ExprCompare) -> String {
    let mut seams = Vec::new();
    for operand in &compare.operands {
        collect_seams(checker, operand, compare.into(), &mut seams);
    }
    let mut text = String::from("(");
    let mut start = compare.start();
    for (seam, operator) in seams {
        text.push_str(checker.slice(TextRange::new(start, seam.start())));
        text.push_str(") ");
        text.push_str(operator.as_str());
        text.push_str(" (");
        start = seam.end();
    }
    text.push_str(checker.slice(TextRange::new(start, compare.end())));
    text.push(')');
    text
}

/// Collect every `&` and `|` that belongs between two comparisons, with the space around it.
fn collect_seams(
    checker: &Checker<'_>,
    expr: &Expr,
    parent: AnyNodeRef<'_>,
    seams: &mut Vec<(TextRange, Operator)>,
) {
    let Some(binary) = bare_mask(checker, expr, parent) else {
        return;
    };
    let left = range_in_parent(checker, &binary.left, binary.into());
    let right = range_in_parent(checker, &binary.right, binary.into());
    collect_seams(checker, &binary.left, binary.into(), seams);
    seams.push((TextRange::new(left.end(), right.start()), binary.op));
    collect_seams(checker, &binary.right, binary.into(), seams);
}
