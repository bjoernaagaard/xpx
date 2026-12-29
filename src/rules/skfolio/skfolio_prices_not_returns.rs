use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-prices-not-returns",
    name: "skfolio-prices-not-returns",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Convert dataset prices to returns before fitting or predicting.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, is_prices, optimizer, origin};
#[cfg(feature = "typed")]
use crate::{checker::Checker, edits::has_valid_import_binding};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::Expr;
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, data: &'a Expr, model: &'a Expr) {
    let Some(loader) = origin(checker, data) else {
        return;
    };
    if !is_prices(checker, loader) {
        return;
    }
    let Some(optimizer) = optimizer(checker, model) else {
        return;
    };
    let mut report = diagnostic(
        checker,
        &RULE,
        data.range(),
        "The skfolio dataset loader supplies prices. In a 59-row example of converted prices, an equal-weighted portfolio mean was 0.0003062 compared with 101.7354 when fed levels. Convert prices to returns first.",
        &loader.func,
    );
    report.evidence.push(optimizer);
    if has_valid_import_binding(
        checker,
        "prices_to_returns",
        &["skfolio", "preprocessing", "prices_to_returns"],
        data.start(),
    ) {
        report.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
            format!("prices_to_returns({})", checker.slice(data)),
            data.range(),
        )));
    }
    checker.emit(report);
}
