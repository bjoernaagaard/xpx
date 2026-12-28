use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_python_ast::helpers::is_const_false;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/stack-dropna",
    name: "stack-dropna",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop `dropna=` and `future_stack=False` from `stack`, which pandas 3 changed.",
};

/// Check a call to `stack`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if call.arguments.find_keyword("dropna").is_some() {
        checker.report(
            &RULE,
            call.range(),
            "stack no longer takes dropna and raises ValueError on pandas 3. Write stack() to \
             keep every row, or stack().dropna(how=\"all\") to drop the rows that are all missing.",
        );
    }
    if let Some(old_stack) = call
        .arguments
        .find_keyword("future_stack")
        .filter(|keyword| is_const_false(&keyword.value))
    {
        let fix = remove_keyword_argument(
            &call.arguments,
            old_stack,
            checker.tokens(),
            checker.source(),
        )
        .map(Fix::unsafe_edit);
        checker.report_full(
            &RULE,
            Severity::Warning,
            call.range(),
            "future_stack=False selects the old stack, which is deprecated on pandas 3. Drop the \
             argument, and call dropna(how=\"all\") if rows that are all missing must go.",
            fix,
        );
    }
}
