use super::{cv_function, evaluates, has_call, member, method, search, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Stmt, traversal};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/score-on-training-rows",
    name: "score-on-training-rows",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Score the model on held-out rows.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(rows) = training_input(checker, call) else {
        return;
    };
    let text = checker.slice(rows).to_ascii_lowercase();
    if text.contains("train") && !held_out(&text) && !held_out_nearby(checker) {
        checker.report(&RULE,call.range(),"This scores training rows without a nearby held-out evaluation. Score the model on rows it never saw during fit.");
    }
}

fn training_input<'a>(checker: &Checker<'_>, call: &'a ExprCall) -> Option<&'a Expr> {
    if method(call) == Some("score") {
        return call.arguments.find_positional(0);
    }
    let (predict, expected) = match call.arguments.find_positional(1)? {
        Expr::Call(c) => (c, "predict"),
        Expr::Subscript(s) => (s.value.as_call_expr()?, "predict_proba"),
        _ => return None,
    };
    if method(predict) != Some(expected)
        || !matches!(
            member(checker, &call.func, "metrics"),
            Some(
                "accuracy_score"
                    | "balanced_accuracy_score"
                    | "f1_score"
                    | "precision_score"
                    | "recall_score"
                    | "r2_score"
                    | "roc_auc_score"
                    | "classification_report"
                    | "confusion_matrix"
            )
        )
    {
        return None;
    }
    single_arg(predict)
}

fn held_out(text: &str) -> bool {
    ["test", "val", "hold"].iter().any(|key| text.contains(key))
}

fn held_out_nearby(checker: &Checker<'_>) -> bool {
    let scored = |call: &ExprCall| {
        if evaluates(call) || method(call) == Some("evaluate") {
            return call.arguments.find_positional(0).is_some_and(|x| {
                let text = checker.slice(x).to_ascii_lowercase();
                held_out(&text)
                    || text
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|word| word.ends_with("_te") || word.ends_with("xte"))
            });
        }
        cv_function(checker, call) || search(checker, call)
    };
    // A nested report function shares evaluation context with its siblings.
    let mut ancestors = checker.semantic().current_statements();
    if let Some(function) = ancestors.find(|stmt| matches!(stmt, Stmt::FunctionDef(_)))
        && let Some(parent) = ancestors.next()
        && let Some(suite) = traversal::suite(function, parent)
    {
        return has_call(&suite, scored);
    }
    has_call(checker.module_body(), scored)
}
