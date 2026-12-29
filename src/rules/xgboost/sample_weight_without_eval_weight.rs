use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/sample-weight-without-eval-weight",
    name: "sample-weight-without-eval-weight",
    pack: Pack::Xgboost,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use validation weights when weighting training data.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use ruff_python_ast::ExprCall;
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        if !crate::rules::unweighted_validation(
            &call.arguments,
            &["eval_set"],
            "sample_weight_eval_set",
        ) {
            return;
        }
        let Some(method) = call.func.as_attribute_expr() else {
            return;
        };
        let Some(evidence) = super::super::estimator_evidence(checker, &method.value) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), "fit() passes sample_weight for training without sample_weight_eval_set, so validation loss and early stopping are evaluated unweighted. Pass sample_weight_eval_set with one weight array per eval_set entry.");
        diagnostic.evidence.push(evidence);
        checker.emit(diagnostic);
    }
}
