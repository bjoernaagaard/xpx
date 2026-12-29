use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-panel-inactive-policy",
    name: "skfolio-panel-inactive-policy",
    pack: Pack::Skfolio,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use compatible inactive policies and panel inputs.",
};

#[cfg(feature = "typed")]
use super::typed::{
    diagnostic, evidence, guarded, import_fix, is_prices, keyword, origin, skfolio,
};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if skfolio(checker, &call.func).is_none() {
        return;
    }
    if name == "AssetPanel" {
        check_fields(checker, call);
        return;
    }
    let Some(policy) = call.arguments.find_keyword("inactive_policy") else {
        return;
    };
    if guarded(checker, call) {
        return;
    }
    let categorical = name == "FieldCategorical";
    let report = match &policy.value {
        Expr::Attribute(attr)
            if categorical
                && attr.attr.as_str() == "ZERO"
                && skfolio(checker, &attr.value) == Some("InactivePolicy") =>
        {
            let mut report = diagnostic(
                checker,
                &RULE,
                policy.range(),
                "skfolio FieldCategorical raises ValueError for InactivePolicy.ZERO because code 0 is a category. Use MISSING and encode inactive entries as -1.",
                &call.func,
            );
            report.evidence.push(evidence(checker, &attr.value));
            report.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
                "MISSING".into(),
                attr.attr.range(),
            )));
            report
        }
        Expr::StringLiteral(s) => {
            let value = s.value.to_str();
            let known = matches!(value, "missing" | "ignore") || (!categorical && value == "zero");
            if known && checker.slice(s).len() == value.len() + 2 {
                let mut report = diagnostic(
                    checker,
                    &RULE,
                    policy.range(),
                    "skfolio panel fields raise TypeError for string inactive_policy values. Pass an InactivePolicy member.",
                    &call.func,
                );
                let edit = Edit::range_replacement(
                    format!("InactivePolicy.{}", value.to_ascii_uppercase()),
                    s.range(),
                );
                report.fix = import_fix(checker, "skfolio.containers", "InactivePolicy", edit);
                report
            } else {
                diagnostic(
                    checker,
                    &RULE,
                    call.range(),
                    "skfolio panel fields raise TypeError for string inactive_policy values. Pass an InactivePolicy member.",
                    &call.func,
                )
            }
        }
        _ => return,
    };
    checker.emit(report);
}

#[cfg(feature = "typed")]
fn check_fields(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Dict(fields)) = call.arguments.find_argument_value("fields", 0) else {
        return;
    };
    if keyword(call, "active_mask").is_none_or(Expr::is_none_literal_expr) {
        return;
    }
    if fields.items.iter().any(|item| {
        item.key.is_some()
            && (item.value.is_list_expr()
                || item.value.as_call_expr().is_some_and(|array| {
                    checker.resolves_unambiguously_to_module(&array.func, "numpy")
                        && checker
                            .semantic()
                            .matches_qualified_name(&array.func, &["numpy", "array"])
                }))
    }) {
        let mut report = diagnostic(
            checker,
            &RULE,
            call.range(),
            "Check the skfolio AssetPanel fields outside active_mask. Raw numeric fields use InactivePolicy.MISSING, which rejected one finite inactive value in a two-asset example.",
            &call.func,
        );
        report.severity = Severity::Warning;
        checker.emit(report);
    }
}

#[cfg(feature = "typed")]
pub fn check_fit<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    let Some(data) = keyword(call, "characteristics") else {
        return;
    };
    let Some(constructor) = origin(checker, model) else {
        return;
    };
    if skfolio(checker, &constructor.func) != Some("CharacteristicsFactorModel")
        || guarded(checker, call)
    {
        return;
    }
    let Some(loader) = origin(checker, data) else {
        return;
    };
    if !is_prices(checker, loader) && skfolio(checker, &loader.func) != Some("prices_to_returns") {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        call.range(),
        "skfolio CharacteristicsFactorModel raises TypeError for a DataFrame supplied as characteristics. Pass an AssetPanel or AssetPanelView.",
        &constructor.func,
    );
    report.evidence.push(evidence(checker, &loader.func));
    checker.emit(report);
}
