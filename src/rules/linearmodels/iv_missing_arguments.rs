use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{INSTRUMENT_MODELS, expected_to_raise, first_keyword};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/iv-missing-arguments",
    name: "iv-missing-arguments",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass dependent, exog, endog and instruments to an instrument model.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if !INSTRUMENT_MODELS.contains(&name) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let gives_fewer = matches!(call.arguments.len(), 2 | 3)
        && lists_every_argument(&call.arguments)
        && first_keyword(call, &["dependent", "exog", "endog", "instruments"]).is_none();
    let instrument = call
        .arguments
        .find_keyword("instrument")
        .and_then(|keyword| keyword.arg.as_ref());
    if (!gives_fewer && instrument.is_none()) || expected_to_raise(checker) {
        return;
    }
    let class = checker.slice(&*call.func);
    if gives_fewer {
        let message = format!(
            "{class} of linearmodels takes dependent, exog, endog and instruments, in that order, and this call gives fewer, so it raises TypeError for the missing argument. statsmodels has an IV2SLS that takes (endog, exog, instrument), where endog is the dependent variable. Pass all four, with None for a part the model does not have."
        );
        checker.report(&RULE, call.range(), message);
    }
    if let Some(instrument) = instrument {
        let message = format!(
            "{class} of linearmodels has no instrument argument and raises TypeError. Its keyword is instruments, and its order is dependent, exog, endog, instruments."
        );
        let fix = call
            .arguments
            .find_keyword("instruments")
            .is_none()
            .then(|| {
                Fix::unsafe_edit(Edit::range_replacement(
                    "instruments".to_string(),
                    instrument.range(),
                ))
            });
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    }
}
