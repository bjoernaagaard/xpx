use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/dbscan-unnormalized-softdtw",
    name: "dbscan-unnormalized-softdtw",
    pack: Pack::Tslearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Safe,
    summary: "Use normalized Soft-DTW distances in TimeSeriesDBSCAN.",
};

const MESSAGE: &str = "TimeSeriesDBSCAN rejects metric=\"softdtw\" with ValueError because unnormalized soft-DTW can be negative. Pass metric=\"softdtw_normalized\" instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(metric) = call.arguments.find_keyword("metric") else {
        return;
    };
    if matches!(checker.slice(&metric.value), "\"softdtw\"" | "'softdtw'") {
        let edit =
            Edit::range_replacement("\"softdtw_normalized\"".to_owned(), metric.value.range());
        checker.report_with_fix(&RULE, metric.range(), MESSAGE, Fix::safe_edit(edit));
    }
}
