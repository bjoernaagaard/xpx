use super::{equality, import_member, numpy_call, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/manual-accuracy",
    name: "manual-accuracy",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use accuracy_score for the mean of equal labels.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some((left, right)) = single_arg(call).and_then(equality) else {
        return;
    };
    if !numpy_call(checker, call, "mean") {
        return;
    }
    let (a, b) = match (asarray(checker, left), asarray(checker, right)) {
        (Some(a), Some(b)) => (a, b),
        _ if label(left) || label(right) => (left, right),
        _ => return,
    };
    let fix = if checker.indexer().comment_ranges().intersects(call.range())
        || [a, b].iter().any(|e| {
            matches!(
                e,
                Expr::Generator(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Starred(_)
            )
        }) {
        None
    } else {
        import_member(checker, "sklearn.metrics", "accuracy_score", call.start()).map(|imports| {
            Fix::unsafe_edits(
                Edit::range_replacement(
                    format!("accuracy_score({}, {})", checker.slice(a), checker.slice(b)),
                    call.range(),
                ),
                imports,
            )
        })
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "The mean of matching labels is accuracy. Use accuracy_score to check label types and lengths.",
        fix,
    );
}

fn asarray<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    single_arg(call).filter(|_| numpy_call(checker, call, "asarray"))
}

fn label(expr: &Expr) -> bool {
    let Expr::Name(n) = expr else { return false };
    matches!(
        n.id.as_str(),
        "y" | "ytrue"
            | "y_true"
            | "ypred"
            | "y_pred"
            | "yhat"
            | "y_hat"
            | "ytest"
            | "y_test"
            | "label"
            | "labels"
            | "pred"
            | "preds"
            | "prediction"
            | "predictions"
            | "target"
            | "targets"
            | "truth"
    )
}
