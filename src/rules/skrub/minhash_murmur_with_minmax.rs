use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skrub/minhash-murmur-with-minmax",
    name: "minhash-murmur-with-minmax",
    pack: Pack::Skrub,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use fast hashing for min-max pairs in MinHashEncoder.",
};

const MESSAGE: &str = "MinHashEncoder does not support minmax_hash=True with hashing='murmur' and raises ValueError at fit time. Use hashing='fast' or set minmax_hash=False.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(hashing) = call.arguments.find_keyword("hashing") else {
        return;
    };
    if matches!(checker.slice(&hashing.value), "'murmur'" | "\"murmur\"") {
        let edit = Edit::range_replacement("\"fast\"".to_owned(), hashing.value.range());
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    }
}
