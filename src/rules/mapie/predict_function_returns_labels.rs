use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::expected_to_raise;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/predict-function-returns-labels",
    name: "predict-function-returns-labels",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass class probabilities to BinaryClassificationController.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Attribute(attr)) = call.arguments.find_argument_value("predict_function", 0)
    else {
        return;
    };
    if attr.attr.as_str() == "predict" && !expected_to_raise(checker) {
        checker.report_with_fix(
        &RULE,
        attr.range(),
        "BinaryClassificationController needs probabilities for each class. Pass predict_proba instead of predict, which returns labels.",
        Fix::unsafe_edit(Edit::range_replacement("predict_proba".to_owned(),attr.attr.range())),
    );
    }
}
