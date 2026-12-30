use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_ignored_test_path, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna/unseeded-sampler",
    name: "unseeded-sampler",
    pack: Pack::Optuna,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `seed=` on stochastic Optuna samplers.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, sampler: &str) {
    if !checker.is_rule_enabled(&RULE) || is_ignored_test_path(checker.path()) {
        return;
    }

    if call.arguments.find_keyword("seed").is_some() || !lists_every_argument(&call.arguments) {
        return;
    }

    let message = format!(
        "{sampler} without seed= draws different trial sequences on every run. Pass seed= (for example seed=0) so hyperparameter optimization is reproducible."
    );
    if let Some(edit) = append_keyword_without_comments(checker, &call.arguments, "seed=0") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
