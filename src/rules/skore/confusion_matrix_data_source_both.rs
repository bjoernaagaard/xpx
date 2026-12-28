use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skore/confusion-matrix-data-source-both",
    name: "confusion-matrix-data-source-both",
    pack: Pack::Skore,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject `data_source=\"both\"` in skore `confusion_matrix()`.",
};

const MESSAGE: &str = "data_source='both' is not supported for skore confusion_matrix() and raises ValueError. Pass data_source='test' or data_source='train'.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("data_source") else {
        return;
    };
    let Expr::StringLiteral(str_lit) = &kw.value else {
        return;
    };
    if str_lit.value.to_str() != "both" {
        return;
    }

    let edit = Edit::range_replacement("\"test\"".to_string(), kw.value.range());
    checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
}
