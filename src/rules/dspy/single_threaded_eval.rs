use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/single-threaded-eval",
    name: "single-threaded-eval",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require explicit `num_threads=` on `dspy.Evaluate(...)` calls.",
};

const MESSAGE: &str = "dspy.Evaluate(...) without num_threads runs sequentially on one thread. Pass num_threads=... for concurrent evaluation.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if call.arguments.find_keyword("num_threads").is_some()
        || has_keyword_unpacking(&call.arguments)
    {
        return;
    }

    if let Some(edit) = append_keyword_without_comments(checker, &call.arguments, "num_threads=8") {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
