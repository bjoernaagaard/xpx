use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::append_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/to-csv-index",
    name: "to-csv-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `index=` to `to_csv`, which writes the index as a first column.",
};

/// Check `df.to_csv(path)`. A call without a path returns text, and `**options` can hold `index`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let arguments = &call.arguments;
    if !checker.is_rule_enabled(&RULE)
        || arguments.is_empty()
        || arguments.find_argument("index", 6).is_some()
        || arguments
            .keywords
            .iter()
            .any(|keyword| keyword.arg.is_none())
    {
        return;
    }
    let fix = append_argument(checker, arguments, "index=False");
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "to_csv writes the index as a first column, and when the index has no name read_csv \
         returns it as \"Unnamed: 0\". Pass index=False, or index=True if the index holds data.",
        fix,
    );
}
