use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{is_unseeded_run, numpy_random_member};
use crate::checker::Checker;
use crate::edits::append_argument_edit;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/unseeded-run",
    name: "unseeded-run",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass a seed to minimize to get the same result again.",
};

const MESSAGE: &str = "minimize without seed starts from a new random state on every run, and two \
                       runs returned different fronts. Pass seed, such as seed=1, to get the same \
                       result again.";

/// Check a call of `pymoo.optimize.minimize`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !is_unseeded_run(checker, call) || seeds_numpy(checker) {
        return;
    }
    let fix = append_argument_edit(checker, &call.arguments, "seed=1").map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

/// Returns `true` if the file seeds `NumPy`, which `numpy-seed-ignored` reports.
fn seeds_numpy(checker: &Checker<'_>) -> bool {
    any_over_body(checker.module_body(), |expr| {
        matches!(
            expr,
            Expr::Call(call) if numpy_random_member(checker, &call.func) == Some("seed")
        )
    })
}
