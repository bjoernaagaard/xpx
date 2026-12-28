use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::effector::is_effector_instance;

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/feature-effect-uncentered-plot",
    name: "feature-effect-uncentered-plot",
    pack: Pack::Effector,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid `centering=False` on `effector.FeatureEffect.plot()`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if !is_effector_instance(checker, &attr.value, &["FeatureEffect"]) {
        return;
    }

    let Some(centering_kw) = call.arguments.find_keyword("centering") else {
        return;
    };
    if !matches!(centering_kw.value, Expr::BooleanLiteral(ref b) if !b.value) {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"zero_integral\"".to_string(),
        centering_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "FeatureEffect.plot(..., centering=False) emits a warning and overrides centering to 'zero_integral' because comparing methods without centering is not meaningful. Pass centering='zero_integral' or centering='zero_start'.",
        fix,
    );
}
