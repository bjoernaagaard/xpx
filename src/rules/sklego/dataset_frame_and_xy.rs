use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/dataset-frame-and-xy",
    name: "dataset-frame-and-xy",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Dataset loaders ignore `return_X_y=True` when `as_frame=True`.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(xy) = call.arguments.find_keyword("return_X_y") else {
        return;
    };
    if !xy.value.as_boolean_literal_expr().is_some_and(|b| b.value)
        || !call
            .arguments
            .find_keyword("as_frame")
            .and_then(|k| k.value.as_boolean_literal_expr())
            .is_some_and(|b| b.value)
    {
        return;
    }
    let fix = remove_keyword_argument(&call.arguments, xy, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    let message = format!(
        "{name} ignores return_X_y=True when as_frame=True and returns one DataFrame with the target in it, so unpacking into X and y raises ValueError \"too many values to unpack\". Drop return_X_y and take the target column from the frame."
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
