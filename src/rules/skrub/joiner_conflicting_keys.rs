use crate::edits::remove_keyword_argument;
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skrub/joiner-conflicting-keys",
    name: "joiner-conflicting-keys",
    pack: Pack::Skrub,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not combine shared and table-specific join keys.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (shared, sides, message) = match name {
        "MultiAggJoiner" => (
            "keys",
            ["main_keys", "aux_keys"],
            "Passing keys= alongside main_keys= or aux_keys= raises ValueError in MultiAggJoiner. Pass either keys= or the pair (main_keys=, aux_keys=).",
        ),
        "fuzzy_join" => (
            "on",
            ["left_on", "right_on"],
            "Passing on= alongside left_on= or right_on= raises ValueError in fuzzy_join. Pass either on= or the pair (left_on=, right_on=).",
        ),
        _ => (
            "key",
            ["main_key", "aux_key"],
            "Passing key= alongside main_key= or aux_key= raises ValueError in skrub joiners. Pass either key= or the pair (main_key=, aux_key=).",
        ),
    };
    let Some(key) = super::non_none(call, shared) else {
        return;
    };
    if !sides
        .iter()
        .any(|side| super::non_none(call, side).is_some())
    {
        return;
    }
    let fix = remove_keyword_argument(&call.arguments, key, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
