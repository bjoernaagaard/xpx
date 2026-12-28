use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::ensure_from_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{formula_words, formulas};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/effects-outside-panel-ols",
    name: "effects-outside-panel-ols",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use PanelOLS for a formula with effects, which the other panel models drop.",
};

const MODELS: &[&str] = &[
    "PooledOLS",
    "RandomEffects",
    "BetweenOLS",
    "FirstDifferenceOLS",
    "FamaMacBeth",
];

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, class: &str) {
    if !MODELS.contains(&class) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    for formula in formulas(checker, call) {
        if !formula_words(formula.text)
            .any(|word| matches!(word, "EntityEffects" | "FixedEffects" | "TimeEffects"))
        {
            continue;
        }
        let message = format!(
            "In linearmodels, only PanelOLS reads EntityEffects, FixedEffects and TimeEffects in a formula, and this model drops the term in {} without an error. On the wage panel PooledOLS, RandomEffects, BetweenOLS, FamaMacBeth and FirstDifferenceOLS each returned the same coefficients with the term as without it. Use PanelOLS.from_formula for the effects, or take the term out.",
            checker.slice(formula)
        );
        let fix = use_panel_ols(checker, call);
        checker.report_full(&RULE, RULE.severity, formula.range(), message, fix);
    }
}

/// Write `PanelOLS` for the class in `<class>.from_formula(...)`.
fn use_panel_ols(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    let class = &call.func.as_attribute_expr()?.value;
    match class.as_ref() {
        // Each module that has one of the other panel models has `PanelOLS` too.
        Expr::Attribute(class) => Some(Fix::unsafe_edit(Edit::range_replacement(
            "PanelOLS".to_string(),
            class.attr.range(),
        ))),
        Expr::Name(class) => {
            let import = if checker.semantic().is_available("PanelOLS") {
                ensure_from_import(checker, "linearmodels", "PanelOLS")
            } else if is_panel_ols_imported(checker) {
                None
            } else {
                return None;
            };
            Some(Fix::unsafe_edits(
                Edit::range_replacement("PanelOLS".to_string(), class.range()),
                import,
            ))
        }
        _ => None,
    }
}

/// Returns `true` if the name `PanelOLS` can only be the class of `linearmodels` here.
fn is_panel_ols_imported(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.lookup_symbol("PanelOLS").binding_id() else {
        return false;
    };
    semantic.scopes[semantic.binding(id).scope]
        .get_all("PanelOLS")
        .all(|id| {
            semantic.binding(id).as_any_import().is_some_and(|import| {
                matches!(
                    import.qualified_name().segments(),
                    ["linearmodels", .., "PanelOLS"]
                )
            })
        })
}
