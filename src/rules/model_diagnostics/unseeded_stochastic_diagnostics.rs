use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_ignored_test_path, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "model_diagnostics/unseeded-stochastic-diagnostics",
    name: "unseeded-stochastic-diagnostics",
    pack: Pack::ModelDiagnostics,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `rng=` seed on stochastic `model_diagnostics` functions.",
};

const NONE_MESSAGE: &str = "rng=None draws unseeded random permutations or subsamples in model_diagnostics and changes results across runs. Pass rng=0 (or a seeded numpy.random.Generator).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, func_name: &str) {
    if !checker.is_rule_enabled(&RULE) || is_ignored_test_path(checker.path()) {
        return;
    }

    if let Some(rng_kw) = call.arguments.find_keyword("rng") {
        if rng_kw.value.is_none_literal_expr() {
            let edit = Edit::range_replacement("0".to_string(), rng_kw.value.range());
            checker.report_with_fix(&RULE, rng_kw.range(), NONE_MESSAGE, Fix::unsafe_edit(edit));
        }
        return;
    }

    if call.arguments.find_keyword("random_state").is_some()
        || !lists_every_argument(&call.arguments)
    {
        return;
    }

    let message = format!(
        "{func_name} without a fixed rng= draws unseeded random permutations or subsamples and changes results across runs. Pass rng=0 (or a seeded numpy.random.Generator)."
    );
    if let Some(edit) = append_keyword(checker, &call.arguments, "rng=0") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
