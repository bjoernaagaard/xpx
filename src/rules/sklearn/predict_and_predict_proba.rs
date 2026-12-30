use super::{member, method, same, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::current_suite;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::any_over_stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/predict-and-predict-proba",
    name: "predict-and-predict-proba",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Reuse ensemble probabilities to derive class labels.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let (Some(predict), Some(rows)) = (call.func.as_attribute_expr(), single_arg(call)) else {
        return;
    };
    let model = &*predict.value;
    let current = checker.semantic().current_statement();
    if !matches!(
        current,
        Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Expr(_)
    ) || !checker.all_assignments_match(model, |e| ensemble(checker, e))
    {
        return;
    }
    let Some(suite) = current_suite(checker) else {
        return;
    };
    let probabilities = |e: &Expr| {
        let Expr::Call(other) = e else { return false };
        matches!(&*other.func, Expr::Attribute(m) if m.attr.as_str() == "predict_proba" && same(&m.value,model))
            && single_arg(other).is_some_and(|x| same(x, rows))
    };
    let fix = if let Some(Stmt::Assign(previous)) = suite.previous_sibling()
        && let [Expr::Name(saved)] = previous.targets.as_slice()
        && saved.id != "_"
        && probabilities(&previous.value)
        && !checker.indexer().comment_ranges().intersects(call.range())
    {
        Some(Fix::unsafe_edit(Edit::range_replacement(
            format!(
                "{}.classes_[{}.argmax(axis=1)]",
                checker.slice(model),
                saved.id
            ),
            call.range(),
        )))
    } else {
        None
    };
    if fix.is_some()
        || suite
            .iter()
            .any(|s| s.range() != current.range() && any_over_stmt(s, probabilities))
    {
        checker.report_full(
            &RULE, RULE.severity, call.range(),
            "predict repeats predict_proba on the same rows. Save the probability matrix and index classes_ with its argmax along axis 1.",
            fix,
        );
    }
}

fn ensemble(checker: &Checker<'_>, value: &Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    let constructor = if method(call) == Some("fit") {
        let Some(Expr::Call(c)) = call.func.as_attribute_expr().map(|m| &*m.value) else {
            return false;
        };
        c
    } else {
        call
    };
    matches!(
        member(checker, &constructor.func, "ensemble"),
        Some("RandomForestClassifier" | "ExtraTreesClassifier" | "BaggingClassifier")
    )
}
