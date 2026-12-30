use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{Callee, first_keyword, is_model};
use crate::rules::{is_option, keyword_value, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/kernel-default-bandwidth",
    name: "kernel-default-bandwidth",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose the bandwidth of a kernel instead of a default that changed.",
};

const WEIGHT_MESSAGE: &str = "weight_type=\"kernel\" with no bandwidth and no optimal_bw uses a default that linearmodels 7.1 changed, from nobs - 2 to a bandwidth selected from the data, and 7.1 gives DefaultBandwidthWarning. On the mroz data the J statistic of IVGMM went from 0.8022 on 7.0 to 0.3794 on 7.1. Write optimal_bw=True, which gives the numbers of 7.1 on both releases and no warning. A bandwidth of your own also gives the same numbers on both.";
const COVARIANCE_MESSAGE: &str = "cov_type=\"kernel\" with no bandwidth and no optimal_bw uses a default that linearmodels 7.1 changed, from nobs - 2 to a bandwidth selected from the data, and 7.1 gives DefaultBandwidthWarning. On the mroz data the first standard error of IVGMM went from 0.3593 on 7.0 to 0.4658 on 7.1. Write optimal_bw=True, which gives the numbers of 7.1 on both releases and no warning. A bandwidth of your own also gives the same numbers on both.";

pub(super) fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, callee: Callee<'a>) {
    let (option, message) = match callee {
        Callee::Function(class) | Callee::Builder { class, .. } => {
            if !matches!(class, "IVGMM" | "IVGMMCUE" | "IVSystemGMM") {
                return;
            }
            ("weight_type", WEIGHT_MESSAGE)
        }
        Callee::Fit(_) => ("cov_type", COVARIANCE_MESSAGE),
    };
    if !keyword_value(call, option).is_some_and(|value| is_option(value, &["kernel"]))
        || first_keyword(call, &["bandwidth", "optimal_bw"]).is_some()
        || !lists_every_argument(&call.arguments)
        || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    if let Callee::Fit(model) = callee
        && !is_model(checker, model, &["IVGMM", "IVGMMCUE"])
    {
        return;
    }
    let fix = append_keyword(checker, &call.arguments, "optimal_bw=True").map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
