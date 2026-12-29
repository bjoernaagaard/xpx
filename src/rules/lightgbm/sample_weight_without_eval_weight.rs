use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/sample-weight-without-eval-weight",
    name: "sample-weight-without-eval-weight",
    pack: Pack::Lightgbm,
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
            &["eval_set", "eval_X", "eval_y"],
            "eval_sample_weight",
        ) {
            return;
        }
        let Some(method) = call.func.as_attribute_expr() else {
            return;
        };
        let Some(evidence) = super::super::estimator_evidence(checker, &method.value) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), "fit() passes sample_weight for training without eval_sample_weight, so validation loss and early stopping are evaluated unweighted. Pass eval_sample_weight with one weight array per validation set.");
        diagnostic.evidence.push(evidence);
        checker.emit(diagnostic);
    }
}
