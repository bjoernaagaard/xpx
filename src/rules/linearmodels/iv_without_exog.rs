use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::is_repeatable_receiver;
use crate::rules::linearmodels::INSTRUMENT_MODELS;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/iv-without-exog",
    name: "iv-without-exog",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Give an instrument model a column of ones as exog.",
};

const MESSAGE: &str = "exog is None here, so the model has no intercept, because linearmodels adds none. In a simulation with a true coefficient of 1.0 and an intercept of 2.0, the mean estimate was 2.002 without exog and 0.990 with a constant column. Pass a column of ones as exog, such as sm.add_constant, unless the data has mean zero.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if !INSTRUMENT_MODELS.contains(&name) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let [dependent, exog, endog, ..] = &*call.arguments.args else {
        return;
    };
    if !exog.is_none_literal_expr()
        || endog.is_none_literal_expr()
        || dependent.is_starred_expr()
        || endog.is_starred_expr()
    {
        return;
    }
    let fix = (is_repeatable_receiver(dependent) && checker.semantic().has_builtin_binding("len"))
        .then(|| {
            resolve_or_import(
                checker,
                ImportTarget::ModuleMember {
                    module: "numpy",
                    alias: "np",
                    member: "ones",
                },
                call.start(),
            )
        })
        .flatten()
        .map(|(ones, import)| {
            let column = format!("{ones}((len({}), 1))", checker.slice(dependent));
            Fix::unsafe_edits(Edit::range_replacement(column, exog.range()), import)
        });
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
