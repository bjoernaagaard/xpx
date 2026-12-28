use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::explicit_masker_fix;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/linear-explainer-deprecated-perturbation",
    name: "linear-explainer-deprecated-perturbation",
    pack: Pack::Shap,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass a masker instead of the deprecated `feature_perturbation=` to `shap.LinearExplainer`.",
};

const MESSAGE: &str = "feature_perturbation= on shap.LinearExplainer is deprecated and emits a FutureWarning. Pass shap.maskers.Independent(data) or shap.maskers.Impute(data) as the masker instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("feature_perturbation") else {
        return;
    };
    let masker = match &keyword.value {
        Expr::NoneLiteral(_) => return,
        Expr::StringLiteral(value) => match value.value.to_str() {
            "interventional" => Some("Independent"),
            "correlation_dependent" => Some("Impute"),
            _ => None,
        },
        _ => None,
    };
    let fix = explicit_masker_fix(checker, call, keyword, masker);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
