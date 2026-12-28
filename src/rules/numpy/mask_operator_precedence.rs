use super::{elementwise_comparison, simple_operand, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{ExprCompare, Operator, token::parenthesized_range};
use ruff_python_semantic::Modules;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/mask-operator-precedence",
    name: "mask-operator-precedence",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Parenthesize comparisons joined by bitwise mask operators.",
};

pub fn check(checker: &mut Checker<'_>, c: &ExprCompare) {
    if c.ops.len() < 2
        || !elementwise_comparison(c)
        || checker.semantic().seen_module(Modules::PANDAS)
    {
        return;
    }
    let Some(bitwise) = c.operands[1..c.ops.len()].iter().find_map(|e| {
        let b = e.as_bin_op_expr()?;
        (matches!(b.op, Operator::BitAnd | Operator::BitOr)
            && parenthesized_range(e.into(), c.into(), checker.tokens()).is_none())
        .then_some(b)
    }) else {
        return;
    };
    let fix = if let ([first, second], [a, _, d]) = (&*c.ops, &*c.operands)
        && [a, &bitwise.left, &bitwise.right, d]
            .into_iter()
            .all(|e| simple_operand(checker, e))
    {
        let op = if bitwise.op == Operator::BitAnd {
            "&"
        } else {
            "|"
        };
        unsafe_replacement(
            checker,
            c,
            format!(
                "({} {first} {}) {op} ({} {second} {})",
                checker.slice(a),
                checker.slice(&*bitwise.left),
                checker.slice(&*bitwise.right),
                checker.slice(d)
            ),
        )
    } else {
        None
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        c.range(),
        "The & and | operators bind tighter than comparisons. Put each comparison in parentheses.",
        fix,
    );
}
