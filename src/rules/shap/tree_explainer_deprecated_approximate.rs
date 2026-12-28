use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/tree-explainer-deprecated-approximate",
    name: "tree-explainer-deprecated-approximate",
    pack: Pack::Shap,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `approximate=` when computing SHAP values, not to `shap.TreeExplainer()`.",
};

const MESSAGE: &str = "The approximate= constructor argument on shap.TreeExplainer is deprecated and emits a DeprecationWarning. Pass approximate= to explainer(X, approximate=...) or explainer.shap_values(X, approximate=...) instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("approximate") else {
        return;
    };
    let fix = remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
