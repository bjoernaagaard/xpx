use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/dtw-mismatched-constraint",
    name: "dtw-mismatched-constraint",
    pack: Pack::Tslearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Match the selected warping constraint to its limit.",
};

const MESSAGE: &str = "global_constraint does not match the constraint parameter passed to tslearn, so the mismatched sakoe_chiba_radius or itakura_max_slope argument is silently ignored.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(global) = call.arguments.find_keyword("global_constraint") else {
        return;
    };
    let itakura = match checker.slice(&global.value) {
        "1" | "'itakura'" | "\"itakura\"" => true,
        "2" | "'sakoe_chiba'" | "\"sakoe_chiba\"" => false,
        _ => return,
    };
    let radius = super::non_none(call, "sakoe_chiba_radius").is_some();
    let slope = super::non_none(call, "itakura_max_slope").is_some();
    let replacement = match (itakura, radius, slope) {
        (true, true, false) => "\"sakoe_chiba\"",
        (false, false, true) => "\"itakura\"",
        (_, true, true) => {
            // Both limits were supplied. Choosing either one would discard the other.
            checker.report(&RULE, call.range(), MESSAGE);
            return;
        }
        _ => return,
    };
    let edit = Edit::range_replacement(replacement.to_owned(), global.value.range());
    checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
}
