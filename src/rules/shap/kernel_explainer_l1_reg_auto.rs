use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{is_string, replace_keyword_value};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/kernel-explainer-l1-reg-auto",
    name: "kernel-explainer-l1-reg-auto",
    pack: Pack::Shap,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace the deprecated `l1_reg='auto'` in `KernelExplainer.shap_values()`.",
};

const MESSAGE: &str = "l1_reg='auto' in KernelExplainer.shap_values() is deprecated and emits a DeprecationWarning. Pass 'num_features(10)', 'aic', 'bic', or a float regularization value instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("l1_reg") else {
        return;
    };
    if !is_string(&keyword.value, "auto") {
        return;
    }
    let fix = replace_keyword_value(checker, keyword, "\"num_features(10)\"");
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
