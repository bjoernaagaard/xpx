use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::feature_engine::is_string_literal;

pub static RULE: RuleMeta = RuleMeta {
    id: "feature_engine/smart-corr-missing-values-raise",
    name: "smart-corr-missing-values-raise",
    pack: Pack::FeatureEngine,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow `missing_values='raise'` when `SmartCorrelatedSelection` ranks by missingness.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(missing_kw) = call.arguments.find_keyword("missing_values") else {
        return;
    };
    if !is_string_literal(&missing_kw.value, "raise") {
        return;
    }
    if call.arguments.keywords.iter().any(|kw| kw.arg.is_none()) {
        return;
    }
    if let Some(method_kw) = call.arguments.find_keyword("selection_method")
        && !is_string_literal(&method_kw.value, "missing_values")
    {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"ignore\"".to_string(),
        missing_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "SmartCorrelatedSelection with selection_method='missing_values' raises ValueError when missing_values='raise'. Pass missing_values='ignore'.",
        fix,
    );
}
