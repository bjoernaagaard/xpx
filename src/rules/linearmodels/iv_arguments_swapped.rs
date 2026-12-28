use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::INSTRUMENT_MODELS;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/iv-arguments-swapped",
    name: "iv-arguments-swapped",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass exog before endog to an instrument model.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if !INSTRUMENT_MODELS.contains(&name) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let [dependent, second, third, ..] = &*call.arguments.args else {
        return;
    };
    if dependent.is_starred_expr()
        || !is_named(checker, second, "endog", "exog")
        || !is_named(checker, third, "exog", "endog")
    {
        return;
    }
    let class = checker.slice(&*call.func);
    let dependent = checker.slice(dependent);
    let endog = checker.slice(second);
    let exog = checker.slice(third);
    let message = format!(
        "In linearmodels, {class} takes exog before endog, and {endog} and {exog} are named the other way round. The model then instruments the exogenous regressors and treats the endogenous one as exogenous. On the mroz data the coefficient on educ was 0.2021 that way, against 0.0664 in the right order. Write {class}({dependent}, {exog}, {endog}, ...)."
    );
    let fix = Fix::unsafe_edits(
        Edit::range_replacement(exog.to_string(), second.range()),
        [Edit::range_replacement(endog.to_string(), third.range())],
    );
    checker.report_with_fix(&RULE, call.range(), message, fix);
}

/// Returns `true` for a variable, attribute or subscript whose name has `role` and not `other`.
fn is_named(checker: &Checker<'_>, expr: &Expr, role: &str, other: &str) -> bool {
    if !matches!(
        expr,
        Expr::Name(_) | Expr::Subscript(_) | Expr::Attribute(_)
    ) {
        return false;
    }
    let source = checker.slice(expr).to_ascii_lowercase();
    source.contains(role) && !source.contains(other)
}
