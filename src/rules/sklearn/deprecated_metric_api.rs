use std::fmt::Write;

use super::{has_trivia, has_unpacking, member};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword, StmtImportFrom, token::parenthesized_range};
use ruff_text_size::{Ranged, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/deprecated-metric-api",
    name: "deprecated-metric-api",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Update deprecated metric and display arguments and imports.",
};

pub fn check_import(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    if import.level == 0
        && import.module.as_deref() == Some("sklearn.metrics.cluster")
        && import.names.iter().any(|a| a.name.as_str() == "entropy")
    {
        checker.report(&RULE,import.range(),
            "sklearn.metrics.cluster.entropy is deprecated since 1.8 and removed in 1.10. Call scipy.stats.entropy on the class counts from np.unique(labels, return_counts=True)[1].");
    }
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    match member(checker, &call.func, "metrics") {
        Some("log_loss" | "d2_log_loss_score") => {
            if let Some(kw) = call.arguments.find_keyword("y_pred") {
                let fix = rename(call, kw, "y_proba");
                checker.report_full(&RULE,RULE.severity,kw.range(),
                    "Scikit-learn 1.9 renamed y_pred to y_proba for log loss. The old name goes away in 1.11.",fix);
            }
            return;
        }
        Some("PrecisionRecallDisplay") => {
            if let Some(kw) = call.arguments.find_keyword("estimator_name")
                && call.arguments.find_keyword("name").is_none()
            {
                checker.report_full(&RULE,RULE.severity,kw.range(),
                    "PrecisionRecallDisplay renamed estimator_name to name in 1.8. The old name goes away in 1.10.",rename(call,kw,"name"));
            }
            return;
        }
        _ => {}
    }
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let display = match (method.attr.as_str(), &*method.value) {
        ("from_predictions" | "from_estimator", class) => member(checker, class, "metrics"),
        ("plot", Expr::Call(ctor)) => member(checker, &ctor.func, "metrics"),
        _ => return,
    };
    if method.attr.as_str() == "from_predictions"
        && matches!(display, Some("PrecisionRecallDisplay" | "DetCurveDisplay"))
        && let Some(kw) = call.arguments.find_keyword("y_pred")
    {
        let fix = rename(call, kw, "y_score");
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "from_predictions renamed y_pred to y_score in 1.8. The old name goes away in 1.10.",
            fix,
        );
    }
    if display == Some("PrecisionRecallDisplay") && call.arguments.keywords.iter().any(plot_arg) {
        let fix = curve_kwargs(checker, call);
        checker.report_full(&RULE,RULE.severity,call.range(),
            "Since 1.9, pass matplotlib arguments in curve_kwargs. Scikit-learn 1.11 stops accepting them directly.",fix);
    }
}

fn rename(call: &ExprCall, kw: &Keyword, name: &str) -> Option<Fix> {
    if call.arguments.find_keyword(name).is_some() {
        return None;
    }
    Some(Fix::unsafe_edit(Edit::range_replacement(
        name.into(),
        kw.arg.as_ref()?.range(),
    )))
}

fn plot_arg(kw: &Keyword) -> bool {
    !matches!(
        kw.arg.as_deref(),
        None | Some(
            "estimator"
                | "X"
                | "y"
                | "y_true"
                | "y_score"
                | "y_pred"
                | "sample_weight"
                | "drop_intermediate"
                | "response_method"
                | "pos_label"
                | "name"
                | "ax"
                | "curve_kwargs"
                | "plot_chance_level"
                | "chance_level_kw"
                | "despine"
        )
    )
}

fn curve_kwargs(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    let args = &call.arguments;
    if has_unpacking(call)
        || args.find_keyword("curve_kwargs").is_some()
        || has_trivia(checker, call)
    {
        return None;
    }
    let first = args.keywords.iter().find(|kw| plot_arg(kw))?;
    let last = args.keywords.last()?;
    if args.args.iter().any(|arg| arg.start() > first.start()) {
        return None;
    }
    let mut kept = String::new();
    let mut moved = String::new();
    for kw in args.keywords.iter().filter(|k| k.start() >= first.start()) {
        if plot_arg(kw) {
            if !moved.is_empty() {
                moved.push_str(", ");
            }
            let range = parenthesized_range((&kw.value).into(), kw.into(), checker.tokens())
                .unwrap_or_else(|| kw.value.range());
            write!(moved, "\"{}\": {}", kw.arg.as_ref()?, checker.slice(range)).ok()?;
        } else {
            write!(kept, "{}, ", checker.slice(kw)).ok()?;
        }
    }
    write!(kept, "curve_kwargs={{{moved}}}").ok()?;
    Some(Fix::unsafe_edit(Edit::range_replacement(
        kept,
        TextRange::new(first.start(), last.end()),
    )))
}
