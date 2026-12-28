use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{keyword_value, last_identifier};
use crate::rules::linearmodels::{expected_to_raise, formula_words, formulas};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/too-many-effects",
    name: "too-many-effects",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Give PanelOLS at most two effects.",
};

const MESSAGE: &str = "PanelOLS takes at most two effects, and entity_effects, time_effects and other_effects together are three or more. linearmodels 7.1 raises ValueError with \"At most two effects supported.\" Use AbsorbingLS, which absorbs any number of categorical variables.";

/// Names of settings, which can hold `None` for an effect.
const SETTINGS: &[&str] = &[
    "self", "cls", "args", "opts", "options", "config", "cfg", "conf", "settings", "params",
    "kwargs",
];

/// Check `PanelOLS(...)`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let is_on = |name| keyword_value(call, name).is_some_and(is_const_true);
    if name == "PanelOLS"
        && is_on("entity_effects")
        && is_on("time_effects")
        && checker.is_rule_enabled(&RULE)
        && has_other_effects(checker, call)
        && !expected_to_raise(checker)
    {
        let fix = drop_other_effects(checker, call);
        checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
    }
}

/// Check `PanelOLS.from_formula(...)`.
pub fn check_formula<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, class: &str) {
    if class != "PanelOLS"
        || !checker.is_rule_enabled(&RULE)
        || !has_other_effects(checker, call)
        || expected_to_raise(checker)
    {
        return;
    }
    for formula in formulas(checker, call) {
        let has_term =
            |terms: &[&str]| formula_words(formula.text).any(|word| terms.contains(&word));
        if has_term(&["EntityEffects", "FixedEffects"]) && has_term(&["TimeEffects"]) {
            let message = format!(
                "PanelOLS takes at most two effects, and {} has two with other_effects as a third. linearmodels 7.1 raises ValueError with \"At most two effects supported.\" Use AbsorbingLS, which absorbs any number of categorical variables.",
                checker.slice(formula)
            );
            let fix = drop_other_effects(checker, call);
            checker.report_full(&RULE, RULE.severity, formula.range(), message, fix);
        }
    }
}

/// Returns `true` if `other_effects` is written as data, or is a variable that only holds data.
fn has_other_effects<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    keyword_value(call, "other_effects").is_some_and(|effects| {
        is_data(checker, effects)
            || checker.all_assignments_match(effects, |value| is_data(checker, value))
    })
}

/// Returns `true` for a subscript, an attribute or a call that cannot be a setting that is `None`.
fn is_data(checker: &Checker<'_>, expr: &Expr) -> bool {
    let is_setting = |object: &Expr| {
        formula_words(checker.slice(object))
            .next()
            .is_some_and(|word| SETTINGS.contains(&word))
    };
    match expr {
        Expr::Subscript(subscript) => !is_setting(&subscript.value),
        Expr::Attribute(attribute) => !is_setting(&attribute.value),
        Expr::Call(call) => !matches!(
            last_identifier(&call.func),
            Some("get" | "pop" | "setdefault" | "getattr")
        ),
        _ => false,
    }
}

fn drop_other_effects(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    let keyword = call.arguments.find_keyword("other_effects")?;
    remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit)
}
