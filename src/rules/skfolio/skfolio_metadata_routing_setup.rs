use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-metadata-routing-setup",
    name: "skfolio-metadata-routing-setup",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Enable metadata routing and request implied volatility on the consuming estimator.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, evidence, keyword, member, origin, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall, Stmt};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    if !["implied_vol", "active_mask", "characteristics", "factors"]
        .iter()
        .any(|key| keyword(call, key).is_some())
    {
        return;
    }
    let Some(parent) = origin(checker, model) else {
        return;
    };
    let Some(name) = skfolio(checker, &parent.func) else {
        return;
    };
    if name != "EmpiricalPrior" && !super::SKFOLIO_OPTIMIZERS.contains(&name) {
        return;
    }
    let enabled = routing_enabled(checker);
    let consumer =
        keyword(call, "implied_vol").and_then(|_| implied_covariance(checker, parent, name));
    if enabled && consumer.is_none() {
        return;
    }
    let message = if enabled {
        "Request implied_vol on the skfolio ImpliedCovariance estimator. Enabling routing alone can still raise UnsetMetadataPassedError."
    } else {
        "Check skfolio metadata routing for this parent fit. Enable routing when required by your scikit-learn configuration and request the key on the consuming estimator."
    };
    let mut report = diagnostic(checker, &RULE, call.range(), message, &parent.func);
    if let Some(covariance) = consumer {
        report.evidence.push(evidence(checker, &covariance.func));
        if enabled && call.range().contains_range(covariance.range()) {
            report.fix = Some(Fix::unsafe_edit(Edit::insertion(
                ".set_fit_request(implied_vol=True)".into(),
                covariance.end(),
            )));
        }
    }
    checker.emit(report);
}

#[cfg(feature = "typed")]
pub(super) fn record_setting(checker: &mut Checker<'_>, stmt: &Stmt) {
    let Stmt::Expr(expr) = stmt else {
        return;
    };
    let Some(call) = expr.value.as_call_expr() else {
        return;
    };
    if keyword(call, "enable_metadata_routing").is_none()
        || member(checker, &call.func, "sklearn") != Some("set_config")
    {
        return;
    }
    // A conditional change is not proof of the state beyond its branch.
    let scope = checker.semantic().scope_id;
    let enabled = boolean(call, "enable_metadata_routing") == Some(true)
        && crate::edits::is_unconditional_in_scope(checker, scope, stmt);
    checker
        .skfolio
        .routing
        .insert(scope, (stmt.range(), enabled));
}

#[cfg(feature = "typed")]
fn routing_enabled(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    let setting = checker.skfolio.routing.get(&semantic.scope_id);
    for stmt in semantic.current_statements().skip(1) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => break,
            Stmt::With(block) => {
                for item in block.items.iter().rev() {
                    if let Some(call) = item.context_expr.as_call_expr()
                        && keyword(call, "enable_metadata_routing").is_some()
                        && member(checker, &call.func, "sklearn") == Some("config_context")
                    {
                        return boolean(call, "enable_metadata_routing") == Some(true)
                            && setting.is_none_or(|(site, _)| site.start() < stmt.start());
                    }
                }
            }
            _ => {}
        }
    }
    setting.is_some_and(|(_, enabled)| *enabled)
}

#[cfg(feature = "typed")]
fn implied_covariance<'a>(
    checker: &Checker<'a>,
    parent: &'a ExprCall,
    name: &str,
) -> Option<&'a ExprCall> {
    let prior = if name == "EmpiricalPrior" {
        parent
    } else {
        let prior = origin(checker, keyword(parent, "prior_estimator")?)?;
        if skfolio(checker, &prior.func) != Some("EmpiricalPrior") {
            return None;
        }
        prior
    };
    let covariance = origin(checker, keyword(prior, "covariance_estimator")?)?;
    (skfolio(checker, &covariance.func) == Some("ImpliedCovariance")).then_some(covariance)
}
