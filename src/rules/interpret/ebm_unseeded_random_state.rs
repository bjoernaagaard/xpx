use ruff_diagnostics::{Fix, IsolationLevel};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "interpret/ebm-unseeded-random-state",
    name: "ebm-unseeded-random-state",
    pack: Pack::Interpret,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid passing `random_state=None` to ExplainableBoosting estimators.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(rs_kw) = call.arguments.find_keyword("random_state") else {
        return;
    };
    if !rs_kw.value.is_none_literal_expr() {
        return;
    }

    let fix = remove_keyword_argument(&call.arguments, rs_kw, checker.tokens(), checker.source())
        .map(|edit| Fix::unsafe_edit(edit).isolate(IsolationLevel::Group(u32::from(call.start()))));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Passing random_state=None disables EBM's deterministic default seed (42) and makes outer bagging and internal validation splits non-reproducible. Pass an integer seed or omit random_state.",
        fix,
    );
}
