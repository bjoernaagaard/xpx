use ruff_python_ast::{Expr, ExprBinOp, Operator, Stmt, helpers::any_over_body};
use ruff_text_size::Ranged;

use super::{binary, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/hand-rolled-expectile",
    name: "hand-rolled-expectile",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use scipy.stats.expectile for weighted prefix and suffix means.",
};

pub fn check(checker: &mut Checker<'_>, division: &ExprBinOp) {
    let Some((weight, _, _)) = weighted_sum(checker, &division.left) else {
        return;
    };
    let Some((other, count, remainder)) = weighted_sum(checker, &division.right) else {
        return;
    };
    let Some((_, subtracted)) = binary(remainder, Operator::Sub) else {
        return;
    };
    if !same(weight, other) || !same(count, subtracted) {
        return;
    }
    let Some(function) = checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_function_def_stmt)
    else {
        return;
    };
    if any_over_body(&function.body, |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        let name = match &*call.func {
            Expr::Attribute(attr) => attr.attr.as_str(),
            Expr::Name(name) => name.id.as_str(),
            _ => return false,
        };
        matches!(name, "cumsum" | "cumulative_sum")
    }) {
        checker.report(
            &RULE,
            division.range(),
            format!(
                "These weighted prefix and suffix sums compute an expectile. Use \
                 scipy.stats.expectile(sample, alpha={}) on SciPy 1.12 or later.",
                checker.slice(weight)
            ),
        );
    }
}

fn weighted_sum<'a>(
    checker: &Checker<'_>,
    expr: &'a Expr,
) -> Option<(&'a Expr, &'a Expr, &'a Expr)> {
    let (lower, upper) = binary(expr, Operator::Add)?;
    let (complement, left) = binary(lower, Operator::Mult)?;
    let (one, weight) = binary(complement, Operator::Sub)?;
    let (other, right) = binary(upper, Operator::Mult)?;
    (checker.slice(one) == "1" && same(weight, other)).then_some((weight, left, right))
}
