use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::effector::effector_member;

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/deprecated-greedy-binning",
    name: "deprecated-greedy-binning",
    pack: Pack::Effector,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated `binning_method='greedy'` and `Greedy()` with `'agglomerative'` / `Agglomerative()`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(kw) = call.arguments.find_keyword("binning_method")
        && let Expr::StringLiteral(lit) = &kw.value
        && lit.value.to_str() == "greedy"
    {
        let fix = Fix::safe_edit(Edit::range_replacement(
            "\"agglomerative\"".to_string(),
            kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            kw.range(),
            "binning_method='greedy' is a deprecated alias in effector. Use binning_method='agglomerative' instead.",
            fix,
        );
    }

    if effector_member(checker, &call.func) == Some("Greedy") {
        checker.report(
            &RULE,
            call.range(),
            "effector.axis_partitioning.Greedy is a deprecated alias for Agglomerative. Use Agglomerative instead.",
        );
    }
}
