use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skrub/minhash-odd-components-minmax",
    name: "minhash-odd-components-minmax",
    pack: Pack::Skrub,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use an even number of components for min-max pairs.",
};

const MESSAGE: &str = "MinHashEncoder with minmax_hash=True requires an even n_components and raises ValueError at fit time when n_components is odd. Pass an even integer or set minmax_hash=False.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(components) = call.arguments.find_keyword("n_components") else {
        return;
    };
    let Expr::NumberLiteral(number) = &components.value else {
        return;
    };
    let Number::Int(count) = &number.value else {
        return;
    };
    let digits = checker.slice(number);
    if !digits.bytes().all(|b| b.is_ascii_digit()) || !digits.ends_with(['1', '3', '5', '7', '9']) {
        return;
    }
    let fix = count.as_u64().map(|value| {
        let even = u128::from(value) + 1;
        Fix::unsafe_edit(Edit::range_replacement(even.to_string(), number.range()))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
