use super::{import_member, member, method, same, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, previous_siblings};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::any_over_expr, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/score-after-predict",
    name: "score-after-predict",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Reuse existing predictions when computing a score.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let [first, second] = &*call.arguments.args else {
        return;
    };
    if !call.arguments.keywords.is_empty()
        || first.is_starred_expr()
        || second.is_starred_expr()
        || !matches!(
            checker.semantic().current_statement(),
            Stmt::Assign(_) | Stmt::Expr(_) | Stmt::AnnAssign(_)
        )
    {
        return;
    }
    let (model, rows, prediction) = match &*call.func {
        Expr::Attribute(m) if m.attr.as_str() == "score" => (&*m.value, first, None),
        _ => {
            let Expr::Call(predict) = second else { return };
            let (Expr::Attribute(m), Some(rows)) = (&*predict.func, single_arg(predict)) else {
                return;
            };
            if m.attr.as_str() != "predict" || !metric(checker, call) {
                return;
            }
            (&*m.value, rows, Some(predict))
        }
    };
    let Some(saved) = previous_prediction(checker, model, rows) else {
        return;
    };
    if !checker.all_assignments_match(model, |value| score_metric(checker, value).is_some()) {
        return;
    }
    let fix = if saved == "_" || checker.indexer().comment_ranges().intersects(call.range()) {
        None
    } else if let Some(prediction) = prediction {
        Some(Fix::unsafe_edit(Edit::range_replacement(
            saved.into(),
            prediction.range(),
        )))
    } else {
        ["accuracy_score", "r2_score"]
            .into_iter()
            .find(|&name| {
                checker.all_assignments_match(model, |v| score_metric(checker, v) == Some(name))
            })
            .and_then(|name| {
                let import = import_member(checker, "sklearn.metrics", name, call.start())?;
                let range =
                    parenthesized_range(second.into(), (&call.arguments).into(), checker.tokens())
                        .unwrap_or_else(|| second.range());
                let text = format!("{name}({}, {saved})", checker.slice(range));
                Some(Fix::unsafe_edits(
                    Edit::range_replacement(text, call.range()),
                    import,
                ))
            })
    };
    checker.report_full(&RULE,RULE.severity,call.range(),format!("This predicts the same rows again. Pass the predictions in {saved} to the metric instead."),fix);
}

fn previous_prediction<'a>(checker: &Checker<'a>, model: &Expr, rows: &Expr) -> Option<&'a str> {
    let suite = current_suite(checker)?;
    for stmt in previous_siblings(&suite).iter().rev() {
        let Stmt::Assign(a) = stmt else { break };
        if let ([Expr::Name(saved)], Expr::Call(call)) = (a.targets.as_slice(), &*a.value)
            && let Expr::Attribute(m) = &*call.func
            && m.attr.as_str() == "predict"
            && single_arg(call).is_some_and(|x| same(rows, x))
        {
            let receiver = match &*m.value {
                Expr::Call(fit) if method(fit) == Some("fit") => {
                    &*fit.func.as_attribute_expr()?.value
                }
                value => value,
            };
            if same(receiver, model) {
                return Some(checker.slice(saved));
            }
        }
        if any_over_expr(
            &a.value,
            |expr| matches!(expr, Expr::Call(call) if matches!(method(call), Some("fit" | "partial_fit" | "set_params"))),
        ) {
            break;
        }
    }
    None
}

fn score_metric(checker: &Checker<'_>, value: &Expr) -> Option<&'static str> {
    let call = value.as_call_expr()?;
    let ctor = if method(call) == Some("fit") {
        call.func.as_attribute_expr()?.value.as_call_expr()?
    } else {
        call
    };
    let name = checker.semantic().resolve_qualified_name(&ctor.func)?;
    if !checker.resolves_unambiguously_to_module(&ctor.func, "sklearn") {
        return None;
    }
    match name.segments() {
        [
            "sklearn",
            "ensemble",
            "RandomForestClassifier"
            | "ExtraTreesClassifier"
            | "GradientBoostingClassifier"
            | "HistGradientBoostingClassifier"
            | "AdaBoostClassifier"
            | "BaggingClassifier",
        ]
        | ["sklearn", "neighbors", "KNeighborsClassifier"]
        | ["sklearn", "neural_network", "MLPClassifier"]
        | ["sklearn", "svm", "SVC" | "NuSVC"]
        | ["sklearn", "naive_bayes", "GaussianNB"] => Some("accuracy_score"),
        [
            "sklearn",
            "ensemble",
            "RandomForestRegressor"
            | "ExtraTreesRegressor"
            | "GradientBoostingRegressor"
            | "HistGradientBoostingRegressor"
            | "AdaBoostRegressor"
            | "BaggingRegressor",
        ]
        | ["sklearn", "neighbors", "KNeighborsRegressor"]
        | ["sklearn", "neural_network", "MLPRegressor"]
        | ["sklearn", "svm", "SVR" | "NuSVR"] => Some("r2_score"),
        _ => None,
    }
}

fn metric(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(
        member(checker, &call.func, "metrics"),
        Some(
            "accuracy_score"
                | "balanced_accuracy_score"
                | "f1_score"
                | "precision_score"
                | "recall_score"
                | "fbeta_score"
                | "confusion_matrix"
                | "classification_report"
                | "r2_score"
                | "mean_squared_error"
                | "root_mean_squared_error"
                | "mean_absolute_error"
                | "mean_absolute_percentage_error"
                | "median_absolute_error"
                | "explained_variance_score"
                | "matthews_corrcoef"
                | "cohen_kappa_score"
        )
    )
}
