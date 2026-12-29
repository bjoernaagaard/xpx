use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-expr-boolean-op",
    name: "polars-expr-boolean-op",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use bitwise operators for Polars masks instead of Python truth tests.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{expression_edit, range_in_parent};
    use crate::rules::polars::typed::{ELEMENT, comparison_evidence, instances};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{BoolOp, Expr, UnaryOp};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
        let (left, right) = match expr {
            Expr::UnaryOp(unary) if unary.op == UnaryOp::Not => (&*unary.operand, None),
            Expr::BoolOp(boolean) => {
                let [first, second, ..] = &*boolean.values else {
                    return;
                };
                (first, Some((boolean.op, second, boolean.values.len())))
            }
            _ => return,
        };
        let left_range = range_in_parent(checker, left, expr.into());
        let evidence = match left {
            Expr::Name(_) | Expr::Call(_) => instances(checker, left, ELEMENT),
            Expr::Compare(cmp) => comparison_evidence(checker, cmp),
            _ => None,
        };
        let Some(evidence) = evidence else { return };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            expr.range(),
            "Python truth testing is ambiguous for Polars expressions and Series. Use parenthesized masks with &, | or ~.",
        );
        diagnostic.evidence = evidence;
        let lhs = checker.slice(left_range);
        if (left_range != left.range() || !left.is_compare_expr())
            && !checker.indexer().comment_ranges().intersects(expr.range())
        {
            let replacement = match right {
                None => Some(format!("~{lhs}")),
                Some((op, rhs, 2)) => {
                    let range = range_in_parent(checker, rhs, expr.into());
                    let operator = if op == BoolOp::And { "&" } else { "|" };
                    (range != rhs.range() || matches!(rhs, Expr::Call(_) | Expr::Name(_)))
                        .then(|| format!("{lhs} {operator} {}", checker.slice(range)))
                }
                _ => None,
            };
            diagnostic.fix =
                replacement.map(|s| Fix::unsafe_edit(expression_edit(checker, expr.range(), s)));
        }
        checker.emit(diagnostic);
    }
}
