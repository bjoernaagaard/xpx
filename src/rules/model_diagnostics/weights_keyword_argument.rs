use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "model_diagnostics/weights-keyword-argument",
    name: "weights-keyword-argument",
    pack: Pack::ModelDiagnostics,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `weights=` and `rng=` instead of `sample_weight=` and `random_state=` in `model_diagnostics`.",
};

const WEIGHTS_MESSAGE: &str = "model_diagnostics functions take weights= rather than sample_weight=, so sample_weight= raises TypeError. Rename sample_weight= to weights=.";
const RNG_MESSAGE: &str = "model_diagnostics functions take rng= rather than random_state=, so random_state= raises TypeError. Rename random_state= to rng=.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, func_name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(kw) = call.arguments.find_keyword("sample_weight")
        && call.arguments.find_keyword("weights").is_none()
        && let Some(arg_name) = &kw.arg
    {
        let edit = Edit::range_replacement("weights".to_string(), arg_name.range());
        checker.report_with_fix(&RULE, kw.range(), WEIGHTS_MESSAGE, Fix::unsafe_edit(edit));
    }

    if supports_rng(func_name)
        && let Some(kw) = call.arguments.find_keyword("random_state")
        && call.arguments.find_keyword("rng").is_none()
        && let Some(arg_name) = &kw.arg
    {
        let edit = Edit::range_replacement("rng".to_string(), arg_name.range());
        checker.report_with_fix(&RULE, kw.range(), RNG_MESSAGE, Fix::unsafe_edit(edit));
    }
}

fn supports_rng(func_name: &str) -> bool {
    matches!(
        func_name,
        "compute_marginal"
            | "plot_marginal"
            | "compute_partial_dependence"
            | "compute_permutation_importance"
            | "plot_permutation_importance"
    )
}
