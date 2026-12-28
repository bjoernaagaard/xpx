use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/legacy-bar-plot",
    name: "legacy-bar-plot",
    pack: Pack::Shap,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Replace the deprecated `shap.bar_plot()` with `shap.plots.bar()`.",
};

const MESSAGE: &str = "shap.bar_plot() is the deprecated legacy bar plot and emits a DeprecationWarning. Compute an Explanation with explainer(X) and call shap.plots.bar(explanation) instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    checker.report(&RULE, call.range(), MESSAGE);
}
