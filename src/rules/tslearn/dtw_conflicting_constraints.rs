use crate::edits::remove_keyword_argument;
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/dtw-conflicting-constraints",
    name: "dtw-conflicting-constraints",
    pack: Pack::Tslearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid passing both warping limits without a global constraint.",
};

const MESSAGE: &str = "Passing both sakoe_chiba_radius and itakura_max_slope without global_constraint raises RuntimeWarning as an exception in tslearn. Pass only one constraint argument or set global_constraint explicitly.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let args = &call.arguments;
    let Some(slope) = super::non_none(call, "itakura_max_slope") else {
        return;
    };
    if super::non_none(call, "sakoe_chiba_radius").is_none()
        || super::non_none(call, "global_constraint")
            .is_some_and(|kw| checker.slice(&kw.value) != "0")
    {
        return;
    }
    let fix = remove_keyword_argument(args, slope, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
