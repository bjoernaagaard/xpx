use super::{full_slice, numpy_call, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprContext, ExprSubscript, Stmt, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/graphical-lasso-loop",
    name: "graphical-lasso-loop",
    pack: Pack::Sklearn,
    severity: Severity::Hint,
    fix_safety: FixSafety::None,
    summary: "Consider graphical_lasso for block coordinate descent.",
};

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    let Some((matrix, others)) = block(checker, sub) else {
        return;
    };
    let written_back = checker.semantic().current_statements().any(|stmt| {
        let Stmt::For(loop_) = stmt else { return false };
        any_over_body(&loop_.body, |expr| {
            let Expr::Subscript(row) = expr else {
                return false;
            };
            let Expr::Tuple(index) = &*row.slice else {
                return false;
            };
            row.ctx == ExprContext::Store
                && same(&row.value, matrix)
                && matches!(index.elts.as_slice(), [_, cols] if same(others, cols))
        })
    });
    if written_back {
        checker.report(
            &RULE,
            sub.range(),
            "This loop updates rows from covariance blocks. Consider sklearn.covariance.graphical_lasso and compare its dual-gap tolerance with the original stopping criterion.",
        );
    }
}

fn block<'a>(checker: &Checker<'_>, sub: &'a ExprSubscript) -> Option<(&'a Expr, &'a Expr)> {
    match (&*sub.value, &*sub.slice) {
        (Expr::Subscript(inner), Expr::Tuple(t)) => {
            let [rows, cols] = t.elts.as_slice() else {
                return None;
            };
            (full_slice(rows) && same(&inner.slice, cols)).then_some((&inner.value, cols))
        }
        (matrix, Expr::Call(c))
            if numpy_call(checker, c, "ix_") && c.arguments.keywords.is_empty() =>
        {
            let [rows, cols] = &*c.arguments.args else {
                return None;
            };
            same(rows, cols).then_some((matrix, rows))
        }
        _ => None,
    }
}
