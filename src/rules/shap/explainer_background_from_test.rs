use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/explainer-background-from-test",
    name: "explainer-background-from-test",
    pack: Pack::Shap,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Do not use test or holdout rows as the background dataset of a SHAP explainer.",
};

const MESSAGE: &str = "Passing holdout or test rows as the SHAP background dataset leaks test distribution statistics into expected_value. Pass training or development background rows (such as shap.sample(X_train, 100)) instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    let keyword_value = |name| arguments.find_keyword(name).map(|keyword| &keyword.value);
    if [
        arguments.find_positional(1),
        keyword_value("data"),
        keyword_value("masker"),
    ]
    .into_iter()
    .flatten()
    .any(is_test_rows)
    {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn is_test_rows(expr: &Expr) -> bool {
    let Expr::Name(name) = expr else {
        return false;
    };
    let name = name.id.to_ascii_lowercase();
    let is_development = ["train", "trn", "fit", "val", "dev", "bg", "background"]
        .iter()
        .any(|part| name.contains(part));
    !is_development
        && (name.starts_with("xtest")
            || name.starts_with("x_test")
            || name
                .split('_')
                .any(|part| matches!(part, "test" | "holdout")))
}
