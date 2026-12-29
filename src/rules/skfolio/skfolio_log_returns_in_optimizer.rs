use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-log-returns-in-optimizer",
    name: "skfolio-log-returns-in-optimizer",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use linear returns as optimizer inputs.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, optimizer, origin, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, data: &'a Expr, model: &'a Expr) {
    let Some(conversion) = origin(checker, data) else {
        return;
    };
    if boolean(conversion, "log_returns") != Some(true)
        || skfolio(checker, &conversion.func) != Some("prices_to_returns")
    {
        return;
    }
    let Some(optimizer) = optimizer(checker, model) else {
        return;
    };
    let Some(option) = conversion.arguments.find_keyword("log_returns") else {
        return;
    };
    let (range, fix) = if data.is_call_expr() {
        (
            option.range(),
            Some(Fix::unsafe_edit(Edit::range_replacement(
                "False".into(),
                option.value.range(),
            ))),
        )
    } else {
        (call.range(), None)
    };
    let mut report = diagnostic(
        checker,
        &RULE,
        range,
        "A skfolio optimizer averages linear asset returns. In a 59-row example, the portfolio mean was 0.0002523 from log returns and 0.0003062 from linear returns. Use prices_to_returns with log_returns=False.",
        &conversion.func,
    );
    report.evidence.push(optimizer);
    report.fix = fix;
    checker.emit(report);
}
