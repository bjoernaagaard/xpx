use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{first_keyword, formula_words, formulas, has_categorical_term};
use crate::rules::{has_keyword_unpacking, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/panel-ols-without-effects",
    name: "panel-ols-without-effects",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Give PanelOLS its effects, or use PooledOLS.",
};

const MESSAGE: &str = "In linearmodels, PanelOLS has no effects unless it is told to, so this call fits pooled OLS. On the wage panel it returned the coefficients of PooledOLS, with exper at 0.0349, against 0.0698 with entity_effects=True. Pass entity_effects=True or time_effects=True for fixed effects, or use PooledOLS to say that none is meant.";

/// Check `PanelOLS(...)`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name != "PanelOLS"
        || first_keyword(call, &["entity_effects", "time_effects", "other_effects"]).is_some()
        || !lists_every_argument(&call.arguments)
        || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    let fix = append_keyword(checker, &call.arguments, "entity_effects=True");
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        MESSAGE,
        fix.map(Fix::unsafe_edit),
    );
}

/// Check `PanelOLS.from_formula(...)`.
pub fn check_formula(checker: &mut Checker<'_>, call: &ExprCall, class: &str) {
    if class != "PanelOLS"
        || call.arguments.find_keyword("other_effects").is_some()
        || has_keyword_unpacking(&call.arguments)
        || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    // `from_formula` takes neither keyword, and `effects-keyword-with-formula` moves the effect
    // that they name into the formula.
    let names_effect = first_keyword(call, &["entity_effects", "time_effects"]).is_some();
    for formula in formulas(checker, call) {
        if !formula.text.contains('~')
            || has_categorical_term(formula.text)
            || formula_words(formula.text)
                .any(|word| matches!(word, "EntityEffects" | "FixedEffects" | "TimeEffects"))
        {
            continue;
        }
        let message = format!(
            "In linearmodels, {} has no EntityEffects or TimeEffects term, so PanelOLS fits pooled OLS. On the wage panel PanelOLS without effects returned the coefficients of PooledOLS, with exper at 0.0349, against 0.0698 with entity effects. Add EntityEffects to the formula, or use PooledOLS.from_formula to say that none is meant.",
            checker.slice(formula)
        );
        let fix = (!names_effect).then(|| {
            Fix::unsafe_edit(Edit::insertion(
                " + EntityEffects".to_string(),
                formula.text_range.end(),
            ))
        });
        checker.report_full(&RULE, RULE.severity, formula.range(), message, fix);
    }
}
