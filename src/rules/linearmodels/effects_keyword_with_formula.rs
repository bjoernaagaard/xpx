use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{
    expected_to_raise, first_keyword, formula_literal, formula_words,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/effects-keyword-with-formula",
    name: "effects-keyword-with-formula",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Write the effects of PanelOLS.from_formula as terms of the formula.",
};

const ENTITY_MESSAGE: &str = "In linearmodels, PanelOLS.from_formula has no entity_effects argument and raises TypeError, because the formula holds the effects. Write EntityEffects as a term of the formula in place of entity_effects=True, as in \"y ~ 1 + x + EntityEffects\".";
const TIME_MESSAGE: &str = "In linearmodels, PanelOLS.from_formula has no time_effects argument and raises TypeError, because the formula holds the effects. Write TimeEffects as a term of the formula in place of time_effects=True, as in \"y ~ 1 + x + TimeEffects\".";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, class: &str) {
    if class != "PanelOLS" {
        return;
    }
    let Some(name) = first_keyword(call, &["entity_effects", "time_effects"]) else {
        return;
    };
    if !checker.is_rule_enabled(&RULE) || expected_to_raise(checker) {
        return;
    }
    let (message, term, same_terms): (_, _, &[&str]) = if name == "entity_effects" {
        (
            ENTITY_MESSAGE,
            "EntityEffects",
            &["EntityEffects", "FixedEffects"],
        )
    } else {
        (TIME_MESSAGE, "TimeEffects", &["TimeEffects"])
    };
    if can_move_to_formula(checker, call, same_terms) {
        let fix = move_to_formula(checker, call, name, term);
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    } else {
        let message = format!(
            "In linearmodels, PanelOLS.from_formula has no {name} argument and raises TypeError. The formula holds the effects, so write EntityEffects or TimeEffects as a term, as in \"y ~ 1 + x + EntityEffects\"."
        );
        checker.report(&RULE, call.range(), message);
    }
}

/// Returns `true` for one effect that is switched on, and a literal formula that lacks its term.
fn can_move_to_formula(checker: &Checker<'_>, call: &ExprCall, same_terms: &[&str]) -> bool {
    let entity = call.arguments.find_keyword("entity_effects");
    let time = call.arguments.find_keyword("time_effects");
    let (Some(keyword), None) = (entity.or(time), entity.and(time)) else {
        return false;
    };
    matches!(&keyword.value, Expr::BooleanLiteral(literal) if literal.value)
        && call
            .arguments
            .args
            .first()
            .and_then(|formula| formula_literal(checker, formula))
            .is_some_and(|formula| {
                !formula_words(formula.text).any(|word| same_terms.contains(&word))
            })
}

fn move_to_formula(checker: &Checker<'_>, call: &ExprCall, name: &str, term: &str) -> Option<Fix> {
    let formula = formula_literal(checker, call.arguments.args.first()?)?;
    let keyword = call.arguments.find_keyword(name)?;
    let removal =
        remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())?;
    let insertion = Edit::insertion(format!(" + {term}"), formula.text_range.end());
    Some(Fix::unsafe_edits(insertion, [removal]))
}
