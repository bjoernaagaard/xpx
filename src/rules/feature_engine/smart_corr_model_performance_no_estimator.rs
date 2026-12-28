use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::feature_engine::is_string_literal;

pub static RULE: RuleMeta = RuleMeta {
    id: "feature_engine/smart-corr-model-performance-no-estimator",
    name: "smart-corr-model-performance-no-estimator",
    pack: Pack::FeatureEngine,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require a non-`None` `estimator=` for `SmartCorrelatedSelection(selection_method='model_performance')`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(method_kw) = call.arguments.find_keyword("selection_method") else {
        return;
    };
    if !is_string_literal(&method_kw.value, "model_performance") {
        return;
    }
    if call.arguments.keywords.iter().any(|kw| kw.arg.is_none()) {
        return;
    }
    if let Some(estimator_kw) = call.arguments.find_keyword("estimator")
        && !estimator_kw.value.is_none_literal_expr()
    {
        return;
    }

    checker.report(
        &RULE,
        call.range(),
        "SmartCorrelatedSelection(selection_method='model_performance') requires an estimator= and raises ValueError when estimator is None. Pass an estimator= or choose another selection_method.",
    );
}
