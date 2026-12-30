use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_ignored_test_path, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "quantile_forest/unseeded-quantile-forest",
    name: "unseeded-quantile-forest",
    pack: Pack::QuantileForest,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `random_state=` on quantile forest regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, ctor: &str) {
    if !checker.is_rule_enabled(&RULE) || is_ignored_test_path(checker.path()) {
        return;
    }

    if call.arguments.find_keyword("random_state").is_some()
        || !lists_every_argument(&call.arguments)
    {
        return;
    }

    let message = format!(
        "{ctor} without random_state= draws different trees and leaf subsamples on every run. Pass random_state= (for example random_state=0) for reproducible quantile predictions."
    );
    if let Some(edit) = append_keyword(checker, &call.arguments, "random_state=0") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
