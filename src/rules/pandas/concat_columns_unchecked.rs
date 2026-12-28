use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::has_column_axis;

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/concat-columns-unchecked",
    name: "concat-columns-unchecked",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "State `join=` when `pd.concat(axis=1)` pairs rows by index label.",
};

/// Check a call to `pd.concat`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE)
        || !has_column_axis(&call.arguments)
        || call.arguments.find_keyword("join").is_some()
    {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        "concat(axis=1) pairs rows by index label and keeps every label of every frame. With one \
         label that differed, two frames of 4 rows gave 5 rows, and both int64 columns became \
         float64 with a missing value. Pass join=\"inner\" to keep only the labels that every \
         frame has, or join=\"outer\" to say that the missing values are meant.",
    );
}
