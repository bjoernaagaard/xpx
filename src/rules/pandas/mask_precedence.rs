use ruff_python_ast::{AnyNodeRef, Expr, ExprCompare, Operator, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::is_set;

use super::{is_mask, is_value_comparison, range_in_parent, replacement};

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
        || !compare.operands.iter().any(Expr::is_bin_op_expr)
    {
        return;
    }
    let operands: Vec<Vec<Piece<'_>>> = compare
        .operands
        .iter()
        .map(|operand| {
            let mut pieces = Vec::new();
            collect_pieces(checker, operand, compare.into(), None, &mut pieces);
            pieces
        })
        .collect();
    if !splits_a_mask(checker, &operands) {
        return;
    }
    let fix = (!tests_flag_bits(&operands))
        .then(|| replacement(checker, compare.range(), split(checker, &operands.concat())))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        compare.range(),
        "The & and | operators bind tighter than comparisons, so this compares against a combined \
         value. Put each comparison in parentheses, as in (df[\"a\"] > 1) & (df[\"b\"] < 3).",
        fix,
    );
}

/// Part of a comparison operand between two `&` or `|` operators.
#[derive(Clone, Copy)]
struct Piece<'a> {
    /// The `&` or `|` in front of it.
    operator: Option<Operator>,
    expr: &'a Expr,
    /// The range of `expr` with its own parentheses.
    range: TextRange,
}

fn collect_pieces<'a>(
    checker: &Checker<'_>,
    expr: &'a Expr,
    parent: AnyNodeRef<'_>,
    operator: Option<Operator>,
    pieces: &mut Vec<Piece<'a>>,
) {
    let range = range_in_parent(checker, expr, parent);
    match expr {
        Expr::BinOp(binary)
            if matches!(binary.op, Operator::BitAnd | Operator::BitOr) && range == expr.range() =>
        {
            collect_pieces(checker, &binary.left, binary.into(), operator, pieces);
            collect_pieces(
                checker,
                &binary.right,
                binary.into(),
                Some(binary.op),
                pieces,
            );
        }
        _ => pieces.push(Piece {
            operator,
            expr,
            range,
        }),
    }
}

/// Sets, flags and integers use `&` and `|` too, so `kinds <= known | extra` and `flags & 4 == 0`
/// can mean what they say. Report an operator between two comparisons, or one that joins a mask
/// to the value beside the comparison.
fn splits_a_mask(checker: &Checker<'_>, operands: &[Vec<Piece<'_>>]) -> bool {
    let [first, between @ .., last] = operands else {
        return false;
    };
    let joins_mask = |beside: &Piece<'_>, others: &[Piece<'_>]| {
        !is_boolean(beside.expr) && others.iter().any(|piece| is_boolean(piece.expr))
    };
    !operands
        .iter()
        .flatten()
        .any(|piece| is_set(checker, piece.expr))
        && (between.iter().any(|pieces| pieces.len() > 1)
            || first
                .split_last()
                .is_some_and(|(beside, others)| joins_mask(beside, others))
            || last
                .split_first()
                .is_some_and(|(beside, others)| joins_mask(beside, others)))
}

/// `(b < 3)`, `b.isna()`, `~b.isna()`, or `((b < 3) | (c > 2))`. A bare `~b` can also be an integer.
fn is_boolean(expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary) if unary.op == UnaryOp::Invert => is_boolean(&unary.operand),
        Expr::BinOp(binary)
            if matches!(
                binary.op,
                Operator::BitAnd | Operator::BitOr | Operator::BitXor
            ) =>
        {
            is_boolean(&binary.left) && is_boolean(&binary.right)
        }
        Expr::Compare(_) | Expr::Call(_) => is_mask(expr),
        _ => false,
    }
}

/// `flags & 4 == 0 & b < 3` tests a bit of `flags`, so `4 == 0` is not one of the comparisons.
fn tests_flag_bits(operands: &[Vec<Piece<'_>>]) -> bool {
    matches!(operands, [first, ..] if matches!(first.as_slice(), [_, .., bits] if bits.expr.is_number_literal_expr()))
}

/// `(df["a"] > 1) & (df["b"] < 3)`.
fn split(checker: &Checker<'_>, pieces: &[Piece<'_>]) -> String {
    let mut text = String::new();
    for comparison in pieces.chunk_by(|_, next| next.operator.is_none()) {
        let (Some(first), Some(last)) = (comparison.first(), comparison.last()) else {
            continue;
        };
        if let Some(operator) = first.operator {
            text.push(' ');
            text.push_str(operator.as_str());
            text.push(' ');
        }
        let source = checker.slice(TextRange::new(first.range.start(), last.range.end()));
        if comparison.len() == 1 && first.range != first.expr.range() {
            text.push_str(source);
        } else {
            text.push('(');
            text.push_str(source);
            text.push(')');
        }
    }
    text
}
