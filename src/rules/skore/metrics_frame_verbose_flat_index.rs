use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skore/metrics-frame-verbose-flat-index",
    name: "metrics-frame-verbose-flat-index",
    pack: Pack::Skore,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject `verbose_name=True` combined with `flat_index=True` in skore `.frame()`.",
};

const MESSAGE: &str = "verbose_name=True is incompatible with flat_index=True in skore MetricsSummaryDisplay.frame() and raises ValueError. Set either flat_index=False or verbose_name=False.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(verbose_kw) = call.arguments.find_keyword("verbose_name") else {
        return;
    };
    let Some(flat_kw) = call.arguments.find_keyword("flat_index") else {
        return;
    };

    if matches!(&verbose_kw.value, Expr::BooleanLiteral(b) if b.value)
        && matches!(&flat_kw.value, Expr::BooleanLiteral(b) if b.value)
    {
        let edit = Edit::range_replacement("False".to_string(), verbose_kw.value.range());
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    }
}
