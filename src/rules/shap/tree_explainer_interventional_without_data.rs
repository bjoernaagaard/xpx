use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{is_string, lacks_background, replace_keyword_value};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/tree-explainer-interventional-without-data",
    name: "tree-explainer-interventional-without-data",
    pack: Pack::Shap,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass background data to `shap.TreeExplainer(feature_perturbation='interventional')`.",
};

const MESSAGE: &str = "TreeExplainer with feature_perturbation='interventional' requires a background dataset and emits a FutureWarning while falling back to tree_path_dependent when data is omitted or None. Pass a background dataset such as shap.sample(X_train, 100) or use feature_perturbation='tree_path_dependent'.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("feature_perturbation") else {
        return;
    };
    if !is_string(&keyword.value, "interventional") || !lacks_background(&call.arguments) {
        return;
    }
    let fix = replace_keyword_value(checker, keyword, "\"tree_path_dependent\"");
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
