use super::{has_unpacking, member, string};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::set_keyword;
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/tuned-threshold-prefit-refit",
    name: "tuned-threshold-prefit-refit",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disable refitting when tuning a prefit classifier's threshold.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.find_keyword("cv").and_then(string) != Some("prefit")
        || has_unpacking(call)
        || args
            .find_keyword("refit")
            .is_some_and(|kw| ruff_python_ast::helpers::is_const_false(&kw.value))
        || member(checker, &call.func, "model_selection") != Some("TunedThresholdClassifierCV")
        || crate::rules::cvxpy::ambiguous_class_binding(checker, &call.func)
    {
        return;
    }
    let fix = set_keyword(checker, args, "refit", "False").map(Fix::unsafe_edit);
    let message = "TunedThresholdClassifierCV with cv=\"prefit\" raises ValueError when refit is true. Set refit=False and tune on held-out calibration rows.";
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        (
            call.func.range(),
            "TunedThresholdClassifierCV uses prefit mode",
        ),
    );
}
