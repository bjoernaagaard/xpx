use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{is_string, lacks_background, replace_keyword_value};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/tree-explainer-path-dependent-model-output",
    name: "tree-explainer-path-dependent-model-output",
    pack: Pack::Shap,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `model_output='raw'` for a path-dependent `shap.TreeExplainer`.",
};

const MESSAGE: &str = "TreeExplainer only supports model_output='raw' with feature_perturbation='tree_path_dependent' (or when no background data is provided) and raises ValueError otherwise. Pass a background dataset with feature_perturbation='interventional' or use model_output='raw'.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    let Some(output) = arguments.find_keyword("model_output") else {
        return;
    };
    if !matches!(&output.value, Expr::StringLiteral(_) | Expr::FString(_))
        || is_string(&output.value, "raw")
    {
        return;
    }
    let path_dependent = arguments
        .find_keyword("feature_perturbation")
        .is_some_and(|keyword| is_string(&keyword.value, "tree_path_dependent"));
    if !path_dependent && !lacks_background(arguments) {
        return;
    }
    let fix = replace_keyword_value(checker, output, "\"raw\"");
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
