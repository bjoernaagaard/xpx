use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/mask-and-rule-conflict",
    name: "mask-and-rule-conflict",
    pack: Pack::Effector,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow passing both `mask=` and `rule=` to `effector` query methods.",
};

const MESSAGE: &str = "effector queries raise ValueError('pass either `mask` or `rule`, not both') when both mask= and rule= are supplied. Pass only one of mask= or rule=.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(mask_kw) = call.arguments.find_keyword("mask") else {
        return;
    };
    if mask_kw.value.is_none_literal_expr() {
        return;
    }

    let Some(rule_kw) = call.arguments.find_keyword("rule") else {
        return;
    };
    if rule_kw.value.is_none_literal_expr() {
        return;
    }

    if let Some(edit) =
        remove_keyword_argument(&call.arguments, rule_kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
