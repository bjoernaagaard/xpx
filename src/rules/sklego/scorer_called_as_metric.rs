use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::imported_name;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/scorer-called-as-metric",
    name: "scorer-called-as-metric",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Scikit-lego fairness scorers take an estimator and data, not two label arrays.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    match call.arguments.args.as_ref() {
        [Expr::Call(inner), ..]
            if imported_name(checker, &call.func, "sklearn") == Some("make_scorer") =>
        {
            if !matches!(
                imported_name(checker, &inner.func, "sklego"),
                Some(
                    "p_percent_score"
                        | "equal_opportunity_score"
                        | "correlation_score"
                        | "subset_score"
                )
            ) {
                return;
            }
            let scorer = checker.slice(&*inner.func);
            let message = format!(
                "{scorer} returns a scorer that takes (estimator, X, y), and make_scorer calls it with (y_true, y_pred), which raises IndexError or TypeError and makes every score of a search NaN. Pass the scorer itself to scoring=."
            );
            let fix = (call.arguments.len() == 1
                && !checker.indexer().comment_ranges().intersects(call.range()))
            .then(|| {
                Fix::unsafe_edit(Edit::range_replacement(
                    checker.slice(inner).into(),
                    call.range(),
                ))
            });
            checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
        }
        [Expr::Name(labels), Expr::Name(predictions)]
            if call.arguments.keywords.is_empty() && label_name(labels.id.as_str()) =>
        {
            let Some(name @ ("p_percent_score" | "equal_opportunity_score")) =
                imported_name(checker, &call.func, "sklego")
            else {
                return;
            };
            let y = &labels.id;
            let p = &predictions.id;
            let message = format!(
                "{name}({y}, {p}) does not compute a score. It reads {y} as the sensitive column and returns a function. Call {name}(column)(model, X, y), where column names the sensitive column of X."
            );
            checker.report(&RULE, call.range(), message);
        }
        _ => {}
    }
}

fn label_name(name: &str) -> bool {
    matches!(name, "y" | "Y" | "label" | "labels" | "target" | "targets")
        || name.strip_prefix('y').is_some_and(|suffix| {
            matches!(
                suffix.strip_prefix('_').unwrap_or(suffix),
                "true" | "test" | "val" | "valid" | "train"
            )
        })
}
