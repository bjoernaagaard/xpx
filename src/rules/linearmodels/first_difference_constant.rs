use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_edits::unwrapped_call_argument;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::last_identifier;
use crate::rules::linearmodels::{
    Formula, Term, expected_to_raise, formula_terms, formulas, skip_whitespace,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/first-difference-constant",
    name: "first-difference-constant",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Take the constant out of a first difference regression.",
};

const ADD_CONSTANT_MESSAGE: &str = "FirstDifferenceOLS takes no constant, and add_constant gives exog one. linearmodels 7.1 raises ValueError with \"Constants are not allowed in first difference regressions.\" Pass the regressors without add_constant.";

/// Check the formulas of `FirstDifferenceOLS.from_formula`.
pub fn check_formula(checker: &mut Checker<'_>, call: &ExprCall, class: &str) {
    if class != "FirstDifferenceOLS" || !checker.is_rule_enabled(&RULE) {
        return;
    }
    for formula in formulas(checker, call) {
        if constant_terms(formula.text).next().is_none() || expected_to_raise(checker) {
            continue;
        }
        let message = format!(
            "FirstDifferenceOLS takes no constant, and {} has a 1 term. linearmodels 7.1 raises ValueError with \"Constants are not allowed in first difference regressions.\" Take the 1 out, because the difference removes the intercept.",
            checker.slice(formula)
        );
        let fix = remove_constant(formula).map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, formula.range(), message, fix);
    }
}

/// Check for `add_constant(...)` as the `exog` of `FirstDifferenceOLS`.
pub fn check_exog(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name != "FirstDifferenceOLS" || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(Expr::Call(exog)) = call.arguments.find_argument_value("exog", 1) else {
        return;
    };
    if last_identifier(&exog.func) != Some("add_constant") || expected_to_raise(checker) {
        return;
    }
    let fix = exog
        .arguments
        .args
        .first()
        .filter(|regressors| !regressors.is_starred_expr())
        .map(|regressors| {
            let regressors = unwrapped_call_argument(
                exog,
                regressors,
                Some((&call.arguments).into()),
                checker.tokens(),
                checker.source(),
            );
            Fix::unsafe_edit(Edit::range_replacement(regressors, exog.range()))
        });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        ADD_CONSTANT_MESSAGE,
        fix,
    );
}

fn constant_terms(formula: &str) -> impl Iterator<Item = Term> {
    formula_terms(formula, |text| text.starts_with('1').then_some(1))
}

/// Take each `1` out with the `+` that joins it to the other terms.
///
/// A `1` that is the only term stays, because a formula needs a right side.
fn remove_constant(formula: Formula<'_>) -> Option<Edit> {
    let text = formula.text;
    let mut kept = String::with_capacity(text.len());
    let mut copied = 0;
    for term in constant_terms(text) {
        if term.operator < copied {
            continue;
        }
        let (start, end) = if text[term.next..].starts_with('+') {
            (term.start, skip_whitespace(text, term.next + 1))
        } else if text[term.operator..].starts_with('+') && !text[term.next..].starts_with('[') {
            (text[..term.operator].trim_end().len(), term.end)
        } else {
            continue;
        };
        kept.push_str(text.get(copied..start)?);
        copied = end;
    }
    if copied == 0 {
        return None;
    }
    kept.push_str(&text[copied..]);
    Some(formula.rewrite(kept))
}
