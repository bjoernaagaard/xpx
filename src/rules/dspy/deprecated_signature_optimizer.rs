use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::dspy::can_use_dspy_module;

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/deprecated-signature-optimizer",
    name: "deprecated-signature-optimizer",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated `dspy.SignatureOptimizer` with `dspy.COPRO`.",
};

const MESSAGE: &str = "SignatureOptimizer is deprecated in DSPy and will be removed in a future release. Use dspy.COPRO instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if can_use_dspy_module(checker) {
        let rename = Edit::range_replacement("dspy.COPRO".to_string(), call.func.range());
        let fix = match ensure_import(checker, "dspy", None) {
            Some(imp) => Fix::unsafe_edits(rename, [imp]),
            None => Fix::unsafe_edit(rename),
        };
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
