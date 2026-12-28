use super::member;
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/column-transformer-removed",
    name: "column-transformer-removed",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop the removed force_int_remainder_cols argument.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(name @ ("ColumnTransformer" | "make_column_transformer")) =
        member(checker, &call.func, "compose")
    else {
        return;
    };
    let Some(keyword) = call.arguments.find_keyword("force_int_remainder_cols") else {
        return;
    };
    let fix = remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE,RULE.severity,call.range(),format!("{name} no longer takes force_int_remainder_cols and raises TypeError on scikit-learn 1.9. Drop the keyword."),fix);
}
