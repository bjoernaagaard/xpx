use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-sklearn-cross-val-predict",
    name: "skfolio-sklearn-cross-val-predict",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use skfolio cross-validation to preserve portfolio predictions.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, evidence, guarded, keyword, member, optimizer, origin, skfolio};
#[cfg(feature = "typed")]
use crate::{checker::Checker, edits::has_valid_import_binding};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if guarded(checker, call) || member(checker, &call.func, "sklearn").is_none() {
        return;
    }
    let (message, proof) = if let Some(cv) = keyword(call, "cv").and_then(|cv| origin(checker, cv))
        && matches!(
            skfolio(checker, &cv.func),
            Some("WalkForward" | "CombinatorialPurgedCV" | "MultipleRandomizedCV")
        ) {
        (
            "scikit-learn cross_val_predict raises ValueError with WalkForward, CombinatorialPurgedCV and MultipleRandomizedCV in skfolio. Use skfolio.model_selection.cross_val_predict.",
            evidence(checker, &cv.func),
        )
    } else {
        if keyword(call, "method").is_some_and(
            |value| !matches!(value,Expr::StringLiteral(s) if s.value.to_str()=="predict"),
        ) {
            return;
        }
        let Some(model) = call
            .arguments
            .find_argument_value("estimator", 0)
            .and_then(|e| optimizer(checker, e))
        else {
            return;
        };
        (
            "scikit-learn cross_val_predict converts a skfolio portfolio prediction into a NumPy array when given a partitioning splitter. Use skfolio.model_selection.cross_val_predict to preserve portfolio objects.",
            model,
        )
    };
    let mut report = diagnostic(checker, &RULE, call.range(), message, &call.func);
    report.evidence.push(proof);
    if has_valid_import_binding(
        checker,
        "cross_val_predict",
        &["skfolio", "model_selection", "cross_val_predict"],
        call.start(),
    ) {
        report.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
            "cross_val_predict".into(),
            call.func.range(),
        )));
    }
    checker.emit(report);
}
