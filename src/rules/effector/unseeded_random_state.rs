use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/unseeded-random-state",
    name: "unseeded-random-state",
    pack: Pack::Effector,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid disabling `effector`'s default seed with `random_state=None`.",
};

const MESSAGE: &str = "Passing random_state=None disables effector's reproducible default seed (21) and makes instance subsampling and region search non-deterministic. Pass an integer seed or omit random_state.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(rs_kw) = call.arguments.find_keyword("random_state") else {
        return;
    };
    if !rs_kw.value.is_none_literal_expr() {
        return;
    }

    if let Some(edit) =
        remove_keyword_argument(&call.arguments, rs_kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
