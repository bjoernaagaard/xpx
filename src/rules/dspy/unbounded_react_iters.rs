use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/unbounded-react-iters",
    name: "unbounded-react-iters",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require explicit `max_iters=` on `dspy.ReAct(...)` calls.",
};

const MESSAGE: &str = "dspy.ReAct(...) without an explicit max_iters relies on the default of 20 tool iterations. Set max_iters=... explicitly to bound latency and token spend.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if call.arguments.find_keyword("max_iters").is_some() || has_keyword_unpacking(&call.arguments)
    {
        return;
    }

    if let Some(edit) = append_keyword_without_comments(checker, &call.arguments, "max_iters=10") {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
