use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{
    Formula, formula_terms, formula_words, formulas, is_word_char, skip_whitespace,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/formula-without-constant",
    name: "formula-without-constant",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Say in a formula whether the model has an intercept.",
};

/// The panel and system models, which never add an intercept to a formula.
const MODELS_WITHOUT_INTERCEPT: &[&str] = &[
    "PanelOLS",
    "PooledOLS",
    "RandomEffects",
    "BetweenOLS",
    "FamaMacBeth",
    "IV3SLS",
    "IVSystemGMM",
    "SUR",
];
/// The models that add an intercept only to a formula without an instrument block.
const MODELS_WITH_BLOCKS: &[&str] = &["OLS", "IV2SLS", "IVGMM", "IVGMMCUE", "IVJIVE", "IVLIML"];

/// The names of constant columns, and the effects, which absorb an intercept.
const CONSTANT_WORDS: &[&str] = &[
    "const",
    "Const",
    "constant",
    "Constant",
    "intercept",
    "Intercept",
    "ones",
    "cons",
    "_cons",
    "EntityEffects",
    "FixedEffects",
    "TimeEffects",
];

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, class: &str) {
    let has_blocks = MODELS_WITH_BLOCKS.contains(&class);
    if (!has_blocks && !MODELS_WITHOUT_INTERCEPT.contains(&class))
        || call.arguments.find_keyword("other_effects").is_some()
        || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    for formula in formulas(checker, call) {
        let drops_intercept = if has_blocks {
            has_instrument_block(formula.text)
        } else {
            formula.text.contains('~')
        };
        if !drops_intercept || settles_intercept(formula.text) {
            continue;
        }
        let source = checker.slice(formula);
        let message = if has_blocks {
            format!(
                "linearmodels adds no intercept to a formula with an instrument block in brackets, where it adds one to a formula without the block, and {source} has no 1 term. On the mroz data IV2SLS gave educ a coefficient of 0.0769 for \"lwage ~ exper + [educ ~ fatheduc + motheduc]\" and 0.0664 for \"lwage ~ 1 + exper + [educ ~ fatheduc + motheduc]\". Write 1 + after the tilde, or - 1 to say that no intercept is meant."
            )
        } else {
            format!(
                "linearmodels adds no intercept to the formula of a panel or system model, where statsmodels and R add one, and {source} has no 1 term. On the wage panel PooledOLS gave exper a coefficient of 0.2184 for \"lwage ~ exper\" and 0.0338 for \"lwage ~ 1 + exper\". Write 1 + after the tilde, or - 1 to say that no intercept is meant."
            )
        };
        let fix = add_constant(formula).map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, formula.range(), message, fix);
    }
}

/// Returns `true` for a formula with a block such as `[educ ~ fatheduc + motheduc]`.
fn has_instrument_block(formula: &str) -> bool {
    formula
        .split('[')
        .skip(1)
        .any(|block| block.split(']').next().is_some_and(|b| b.contains('~')))
}

/// Returns `true` for a formula that has an intercept, says that it has none, or has terms that
/// span one.
fn settles_intercept(formula: &str) -> bool {
    let is_minus_one = |(minus, _): (usize, &str)| {
        formula[skip_whitespace(formula, minus + 1)..]
            .strip_prefix('1')
            .is_some_and(|rest| !rest.starts_with(is_word_char))
    };
    formula_terms(formula, |text| text.starts_with(['0', '1']).then_some(1))
        .next()
        .is_some()
        || formula.match_indices('-').any(is_minus_one)
        || formula_words(formula).any(|word| CONSTANT_WORDS.contains(&word))
        || formula
            .match_indices("C(")
            .any(|(start, _)| !formula[..start].ends_with(is_word_char))
}

fn add_constant(formula: Formula<'_>) -> Option<Edit> {
    let (left, right) = formula.text.split_once('~')?;
    let right = right.trim_start();
    (!right.is_empty()).then(|| formula.rewrite(format!("{left}~ 1 + {right}")))
}
