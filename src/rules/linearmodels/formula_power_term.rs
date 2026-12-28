use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{formula_terms, formulas, is_word_char, skip_whitespace};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/formula-power-term",
    name: "formula-power-term",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Write I() around the powers of values in a formula.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    for formula in formulas(checker, call) {
        let text = formula.text;
        let mut fixed = String::new();
        let mut copied = 0;
        for term in formula_terms(text, power_len) {
            fixed.push_str(&text[copied..term.start]);
            fixed.push_str("I(");
            fixed.push_str(&text[term.start..term.end]);
            fixed.push(')');
            copied = term.end;
        }
        if copied == 0 {
            continue;
        }
        fixed.push_str(&text[copied..]);
        let message = format!(
            "A linearmodels formula reads ** as a power of interactions, not of the values, so a term such as exper**2 in {} is exper itself. \"lwage ~ 1 + exper + exper**2\" gave a model with the columns Intercept and exper, with no error. Write I(exper**2) for the squared values.",
            checker.slice(formula)
        );
        let fix = Fix::unsafe_edit(formula.rewrite(fixed));
        checker.report_with_fix(&RULE, formula.range(), message, fix);
    }
}

/// The length of `<name> ** <digits>` at the start of `text`.
fn power_len(text: &str) -> Option<usize> {
    if !text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    let name_len = text.find(|c| !is_word_char(c))?;
    let operator = skip_whitespace(text, name_len);
    let exponent = text[operator..].strip_prefix("**")?.trim_start();
    let digits = exponent.trim_start_matches(|c: char| c.is_ascii_digit());
    (digits.len() < exponent.len()).then_some(text.len() - digits.len())
}
