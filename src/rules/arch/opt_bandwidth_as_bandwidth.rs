use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/opt-bandwidth-as-bandwidth",
    name: "opt-bandwidth-as-bandwidth",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `bandwidth`, not `opt_bandwidth`, back to an `arch` kernel covariance estimator.",
};

/// Kernels that are 0 beyond a finite lag, where arch 9.0 uses `opt_bandwidth - 1`.
const FINITE_KERNELS: &[&str] = &[
    "Bartlett",
    "Gallant",
    "NeweyWest",
    "Parzen",
    "ParzenCauchy",
    "ParzenGeometric",
    "ParzenRiesz",
    "TukeyHamming",
    "TukeyHanning",
    "TukeyParzen",
];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if !FINITE_KERNELS.contains(&name) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(keyword) = call.arguments.find_keyword("bandwidth") else {
        return;
    };
    let Expr::Attribute(value) = &keyword.value else {
        return;
    };
    if value.attr.as_str() != "opt_bandwidth" {
        return;
    }
    let message = format!(
        "Since arch 9.0 {} uses opt_bandwidth minus 1 as its bandwidth, so passing opt_bandwidth back gives another estimate. Bartlett gave a long run variance of 0.5245 on its own and 0.5158 with bandwidth=opt_bandwidth. Write bandwidth={}.bandwidth to repeat the estimate.",
        checker.slice(&*call.func),
        checker.slice(&*value.value),
    );
    let edit = Edit::range_replacement("bandwidth".to_string(), value.attr.range());
    checker.report_with_fix(&RULE, keyword.range(), message, Fix::unsafe_edit(edit));
}
