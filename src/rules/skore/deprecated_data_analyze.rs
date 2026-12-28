use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skore/deprecated-data-analyze",
    name: "deprecated-data-analyze",
    pack: Pack::Skore,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated `data.analyze()` with `data.summarize()` in skore.",
};

const MESSAGE: &str = "data.analyze() is deprecated in skore and emits a FutureWarning. Call data.summarize() instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Expr::Attribute(inner) = attr.value.as_ref() else {
        return;
    };
    if inner.attr.as_str() != "data" {
        return;
    }

    let edit = Edit::range_replacement("summarize".to_string(), attr.attr.range());
    checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::safe_edit(edit));
}
