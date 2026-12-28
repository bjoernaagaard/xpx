use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::explicit_masker_fix;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/linear-explainer-removed-feature-dependence",
    name: "linear-explainer-removed-feature-dependence",
    pack: Pack::Shap,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass a masker instead of the removed `feature_dependence=` to `shap.LinearExplainer`.",
};

const MESSAGE: &str = "feature_dependence= was removed from shap.LinearExplainer and raises ValueError. Pass shap.maskers.Independent(data) or shap.maskers.Impute(data) as the masker instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("feature_dependence") else {
        return;
    };
    let masker = match &keyword.value {
        Expr::StringLiteral(value) => match value.value.to_str() {
            "independent" | "interventional" => Some("Independent"),
            "correlation_dependent" => Some("Impute"),
            _ => None,
        },
        _ => None,
    };
    let fix = explicit_masker_fix(checker, call, keyword, masker);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
