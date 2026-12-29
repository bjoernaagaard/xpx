use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/transformed-target-pipeline-weight",
    name: "transformed-target-pipeline-weight",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Route sample weights to the inner pipeline step in TransformedTargetRegressor.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{member, pipeline_parameter_fix};
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::{TypeProvider, TypeUncertainty};
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
        let Some(weight) = call.arguments.find_keyword("sample_weight") else {
            return;
        };
        if weight.value.is_none_literal_expr() || checker.enables_sklearn_metadata_routing() {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let Some(ctor) = facts.unchanged_estimator_call(model) else {
            return;
        };
        if member(checker, &ctor.func, "compose") != Some("TransformedTargetRegressor") {
            return;
        }
        let Some(regressor) = ctor.arguments.find_argument_value("regressor", 0) else {
            return;
        };
        let Some(evidence) = facts.instance_evidence(regressor, "sklearn", |module, name| {
            module == "sklearn.pipeline" && name == "Pipeline"
        }) else {
            return;
        };
        let Some(target) = facts.instance_evidence(model, "sklearn", |module, name| {
            module == "sklearn.compose._target" && name == "TransformedTargetRegressor"
        }) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), "TransformedTargetRegressor forwards sample_weight directly to its inner regressor, which raises ValueError on a Pipeline unless metadata routing is enabled and each step declares set_fit_request(sample_weight=...).");
        diagnostic.evidence.extend([target, evidence]);
        // A named pipeline can change after the wrapper captures it but before fit.
        if let Some(pipeline) = facts.unchanged_call(regressor, model.range(), |_| true)
            && let Some(kind @ ("Pipeline" | "make_pipeline")) =
                member(checker, &pipeline.func, "pipeline")
            && let Some(key) = &weight.arg
        {
            // make_pipeline names the returned instance, not the factory that made it.
            diagnostic.fix = pipeline_parameter_fix(call, pipeline, kind, key, |step| {
                let (classes, uncertainty) = facts.provider().nominal_fqns(step);
                match (classes.as_slice(), uncertainty) {
                    ([class], TypeUncertainty::None) if class.module.starts_with("sklearn.") => {
                        Some(class.name.to_ascii_lowercase())
                    }
                    ([], TypeUncertainty::Dynamic | TypeUncertainty::Unresolved) => {
                        let ctor = step.as_call_expr()?;
                        if !checker.resolves_unambiguously_to_module(&ctor.func, "sklearn") {
                            return None;
                        }
                        let path = checker.semantic().resolve_qualified_name(&ctor.func)?;
                        super::super::pipeline_class_name(path.segments().last()?)
                    }
                    _ => None,
                }
            });
        }
        checker.emit(diagnostic);
    }
}
