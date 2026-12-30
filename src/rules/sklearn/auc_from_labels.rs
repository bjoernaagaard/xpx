use super::{following, member};
use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, Stmt, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/auc-from-labels",
    name: "auc-from-labels",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass scores or probabilities to ranking metrics and probability losses.",
};

fn ranking(name: &str) -> bool {
    matches!(
        name,
        "roc_auc_score"
            | "average_precision_score"
            | "roc_curve"
            | "precision_recall_curve"
            | "det_curve"
    )
}

fn loss(name: &str) -> bool {
    matches!(name, "log_loss" | "brier_score_loss")
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(method) = &*call.func
        && method.attr.as_str() == "predict"
    {
        assigned(checker, call, &method.value);
        return;
    }
    let Some(metric) = member(checker, &call.func, "metrics") else {
        return;
    };
    if metric == "make_scorer" {
        scorer(checker, call);
        return;
    }
    if !ranking(metric) && !loss(metric) {
        return;
    }
    let Some(score) = call.arguments.find_positional(1) else {
        return;
    };
    if ranking(metric)
        && let Some(index) = first_column(score)
    {
        let fix = call
            .arguments
            .find_keyword("pos_label")
            .is_none()
            .then(|| Fix::unsafe_edit(Edit::range_replacement("1".into(), index.range())));
        checker.report_full(&RULE,Severity::Warning,call.range(),"Column 0 of predict_proba scores the first class. Use column 1 for the positive class.",fix);
        return;
    }
    let Expr::Call(pred) = score else { return };
    let Expr::Attribute(method) = &*pred.func else {
        return;
    };
    let multi = call.arguments.find_keyword("multi_class").is_some();
    let rename = || Edit::range_replacement("predict_proba".into(), method.attr.range());
    let positive = || Edit::insertion("[:, 1]".into(), pred.end());
    let (message, fix) = match method.attr.as_str() {
        "predict" if returns_scores(checker, &method.value) => return,
        "predict" if multi && metric == "roc_auc_score" => (
            "Multiclass ROC AUC needs a probability for each class. Pass predict_proba(X).",
            Some(Fix::unsafe_edit(rename())),
        ),
        "predict" if calibrating(checker, pred) => return,
        "predict" if metric == "log_loss" => {
            checker.report_full(&RULE,Severity::Error,pred.range(),"log_loss expects probabilities. Passing class labels gives every wrong prediction the maximum loss. Use predict_proba(X).", Some(Fix::unsafe_edit(rename())));
            return;
        }
        "predict" if metric == "brier_score_loss" => (
            "brier_score_loss needs probabilities. Use predict_proba(X)[:, 1].",
            Some(Fix::unsafe_edits(rename(), [positive()])),
        ),
        "predict" if !multi => {
            checker.report(&RULE,call.range(),format!("{metric} ranks rows by score. Pass predict_proba(X)[:, 1] or decision_function(X) instead of class labels."));
            return;
        }
        "decision_function" if loss(metric) => (
            "Decision scores can fall outside [0, 1]. Pass predict_proba(X) to this loss.",
            Some(Fix::unsafe_edit(rename())),
        ),
        "predict_proba" if !multi && metric == "roc_auc_score" => (
            "roc_auc_score needs one score per row. Pass predict_proba(X)[:, 1] or set multi_class for multiclass targets.",
            None,
        ),
        "predict_proba"
            if !multi && matches!(metric, "roc_curve" | "precision_recall_curve" | "det_curve") =>
        {
            (
                "The curve needs one score per row. Pass predict_proba(X)[:, 1].",
                Some(Fix::unsafe_edit(positive())),
            )
        }
        _ => return,
    };
    checker.report_full(&RULE, Severity::Error, call.range(), message, fix);
}

fn first_column(score: &Expr) -> Option<&Expr> {
    let sub = score.as_subscript_expr()?;
    let method = sub.value.as_call_expr()?.func.as_attribute_expr()?;
    let [Expr::Slice(rows), index] = sub.slice.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    (method.attr.as_str()=="predict_proba" && rows.lower.is_none() && rows.upper.is_none() && rows.step.is_none()
        && matches!(index, Expr::NumberLiteral(n) if matches!(&n.value,Number::Int(i) if i.as_i64()==Some(0)))).then_some(index)
}

fn calibrating(checker: &Checker<'_>, pred: &ExprCall) -> bool {
    pred.arguments.args.first().is_some_and(|x| {
        let text = checker.slice(x).to_ascii_lowercase();
        ["pred", "prob", "score"]
            .iter()
            .any(|name| text.contains(name))
    })
}

fn returns_scores<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> bool {
    checker.all_assignments_match(receiver, |expr| {
        let Expr::Call(ctor) = expr else { return false };
        let Some(name) = checker.semantic().resolve_qualified_name(&ctor.func) else {
            return false;
        };
        let [root @ ("xgboost" | "lightgbm"), "train" | "Booster"] = name.segments() else {
            return false;
        };
        checker.resolves_unambiguously_to_module(&ctor.func, root)
    }) || checker.module_body().iter().any(|stmt| {
        let neural = |module: &str| {
            ["keras", "tensorflow", "torch"]
                .iter()
                .any(|lib| module.contains(lib))
        };
        match stmt {
            Stmt::Import(i) => i.names.iter().any(|a| neural(a.name.as_str())),
            Stmt::ImportFrom(i) => {
                i.module.as_deref().is_some_and(neural)
                    || i.names.iter().any(|a| neural(a.name.as_str()))
            }
            _ => false,
        }
    })
}

fn assigned<'a>(checker: &mut Checker<'a>, pred: &'a ExprCall, receiver: &'a Expr) {
    let Stmt::Assign(a) = checker.semantic().current_statement() else {
        return;
    };
    let [Expr::Name(var)] = a.targets.as_slice() else {
        return;
    };
    if a.value.range() != pred.range()
        || calibrating(checker, pred)
        || returns_scores(checker, receiver)
    {
        return;
    }
    let later = following(checker);
    let end = later
        .iter()
        .position(|stmt| {
            let Stmt::Assign(other) = stmt else {
                return false;
            };
            other
                .targets
                .iter()
                .any(|t| matches!(t, Expr::Name(n) if n.id == var.id))
        })
        .unwrap_or(later.len());
    for (matches_metric, severity, message) in [
        (
            ranking as fn(&str) -> bool,
            Severity::Warning,
            "This metric ranks rows by score. Pass predict_proba(X)[:, 1] or decision_function(X).",
        ),
        (
            loss,
            Severity::Error,
            "This loss needs probabilities. Pass predict_proba(X).",
        ),
    ] {
        if any_over_body(&later[..end], |expr| {
            matches!(expr,Expr::Call(c) if
            matches!(c.arguments.find_positional(1),Some(Expr::Name(n)) if n.id==var.id)
            && member(checker,&c.func,"metrics").is_some_and(matches_metric))
        }) {
            checker.report_full(
                &RULE,
                severity,
                a.range(),
                format!("{} holds predicted labels. {message}", var.id),
                None,
            );
        }
    }
}

fn scorer<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if has_keyword_unpacking(&call.arguments)
        || ["response_method", "needs_proba", "needs_threshold"]
            .iter()
            .any(|key| call.arguments.find_keyword(key).is_some())
    {
        return;
    }
    let Some(metric) = call
        .arguments
        .find_positional(0)
        .and_then(|e| member(checker, e, "metrics"))
    else {
        return;
    };
    if !matches!(metric, "roc_auc_score" | "average_precision_score") {
        return;
    }
    let fix = append_keyword(
        checker,
        &call.arguments,
        r#"response_method=("decision_function", "predict_proba")"#,
    )
    .map(Fix::unsafe_edit);
    checker.report_full(
        &RULE,
        Severity::Warning,
        call.range(),
        format!("make_scorer calls predict by default, so {metric} ranks labels. Set response_method on scikit-learn 1.4 or later."),
        fix,
    );
}
