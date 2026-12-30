use super::member;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/fit-params-keyword",
    name: "fit-params-keyword",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace fit_params on model selection calls.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("fit_params") else {
        return;
    };
    let Some(name) = member(checker, &call.func, "model_selection") else {
        return;
    };
    let version = match name {
        "cross_val_score" | "cross_validate" | "cross_val_predict" => "1.4",
        "learning_curve" | "validation_curve" | "permutation_test_score" => "1.6",
        "GridSearchCV" | "RandomizedSearchCV" | "HalvingGridSearchCV" | "HalvingRandomSearchCV" => {
            let fix = crate::edits::remove_keyword_argument(
                &call.arguments,
                keyword,
                checker.tokens(),
                checker.source(),
            )
            .map(Fix::unsafe_edit);
            checker.report_full(
                &RULE,
                RULE.severity,
                call.range(),
                format!("{name} rejects fit_params on scikit-learn 1.9. Pass its entries to fit instead."),
                fix,
            );
            return;
        }
        _ => return,
    };
    let fix = keyword
        .arg
        .as_ref()
        .filter(|_| {
            !has_keyword_unpacking(&call.arguments)
                && call.arguments.find_keyword("params").is_none()
        })
        .map(|arg| Fix::unsafe_edit(Edit::range_replacement("params".into(), arg.range())));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("{name} rejects fit_params on scikit-learn 1.9. Use params on {version} or later."),
        fix,
    );
}
