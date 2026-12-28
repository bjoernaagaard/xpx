use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/removed-sd-parameter",
    name: "removed-sd-parameter",
    pack: Pack::Pymc,
    severity: Severity::Error,
    fix_safety: FixSafety::Safe,
    summary: "Replace removed `sd=` keyword argument with `sigma=` on PyMC distributions.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("sd") else {
        return;
    };
    if call.arguments.find_keyword("sigma").is_some() {
        return;
    }

    let value = checker.slice(&kw.value);
    let message = format!(
        "PyMC distributions removed the sd= keyword argument and raise TypeError. Use sigma={value} instead."
    );
    let has_kw_unpacking = call.arguments.keywords.iter().any(|k| k.arg.is_none());
    if !has_kw_unpacking && let Some(arg) = kw.arg.as_ref() {
        let fix = Fix::safe_edit(Edit::range_replacement("sigma".to_string(), arg.range()));
        checker.report_with_fix(&RULE, kw.range(), message, fix);
    } else {
        checker.report(&RULE, kw.range(), message);
    }
}
