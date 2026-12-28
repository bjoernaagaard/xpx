use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::dspy::is_inside_dspy_module;

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/cache-disabled-in-module",
    name: "cache-disabled-in-module",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid disabling DSPy cache inside a `dspy.Module` subclass.",
};

const MESSAGE: &str = "Disabling cache inside a dspy.Module prevents evaluation and optimization reuse. Control cache policy in the runner instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, member: &str) {
    if !checker.is_rule_enabled(&RULE) || !is_inside_dspy_module(checker) {
        return;
    }

    match member {
        "configure_cache" => {
            checker.report(&RULE, call.range(), MESSAGE);
        }
        "context" => {
            let Some(cache_kw) = call.arguments.find_keyword("cache") else {
                return;
            };
            if !matches!(cache_kw.value, Expr::BooleanLiteral(ref lit) if !lit.value) {
                return;
            }
            if let Some(edit) = remove_keyword_argument(
                &call.arguments,
                cache_kw,
                checker.tokens(),
                checker.source(),
            ) {
                checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
            } else {
                checker.report(&RULE, call.range(), MESSAGE);
            }
        }
        _ => {}
    }
}
