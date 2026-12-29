use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/predict-disabled-shape-check",
    name: "predict-disabled-shape-check",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep LightGBM's prediction feature-count check enabled.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{
        LGBM_ESTIMATORS, estimator_evidence, is_lightgbm_symbol, training_evidence,
    };
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Evidence;
    use crate::types::unique_reaching_call;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall, token::parenthesized_range};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some(kw) = call.arguments.find_keyword("predict_disable_shape_check") else {
            return;
        };
        if !kw.value.as_boolean_literal_expr().is_some_and(|b| b.value)
            && kw
                .value
                .as_string_literal_expr()
                .is_none_or(|s| s.value.to_str() != "true")
        {
            return;
        }
        let Some(method) = call.func.as_attribute_expr() else {
            return;
        };
        let Some(evidence) = prediction_evidence(checker, &method.value, method.attr.as_str())
        else {
            return;
        };
        let range = parenthesized_range((&kw.value).into(), kw.into(), checker.tokens())
            .unwrap_or(kw.value.range());
        if checker.indexer().comment_ranges().intersects(range) {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, range, "This flag bypasses LightGBM's feature-count check in the prediction engine. Keep the check enabled and pass features in training order.");
        diagnostic.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
            "False".into(),
            range,
        )));
        diagnostic.evidence.push(evidence);
        checker.emit(diagnostic);
    }

    fn prediction_evidence<'a>(
        checker: &Checker<'a>,
        model: &'a Expr,
        method: &str,
    ) -> Option<Evidence> {
        let facts = checker.facts()?;
        // Real estimators can have gradual mixin bases. Prove the documented
        // booster_ property from its owner instead of a gradual attribute type.
        if method == "predict"
            && let Expr::Attribute(attr) = model
            && attr.attr.as_str() == "booster_"
        {
            return estimator_evidence(checker, &attr.value);
        }
        // cv returns a heterogeneous dict. Only the explicit opt-in proves this key.
        if method == "predict"
            && let Expr::Subscript(item) = model
            && item
                .slice
                .as_string_literal_expr()
                .is_some_and(|s| s.value.to_str() == "cvbooster")
            && let Some(cv) = unique_reaching_call(facts, &item.value)
            && is_lightgbm_symbol(checker, &cv.func, "cv")
            && cv
                .arguments
                .find_keyword("return_cvbooster")
                .is_some_and(|kw| kw.value.as_boolean_literal_expr().is_some_and(|b| b.value))
        {
            return training_evidence(checker, cv);
        }
        facts.instance_evidence(model, "lightgbm", |module, name| {
            if method == "predict_proba" {
                return module == "lightgbm.sklearn" && name == "LGBMClassifier";
            }
            matches!(
                (module, name),
                ("lightgbm.basic", "Booster") | ("lightgbm.engine", "CVBooster")
            ) || (module == "lightgbm.sklearn" && LGBM_ESTIMATORS.contains(&name))
        })
    }
}
