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
use crate::{
    checker::Checker,
    edits::{ImportTarget, resolve_or_import},
    rules::arch::own_line_indentation,
};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall, Stmt};
#[cfg(feature = "typed")]
use ruff_python_semantic::Imported;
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
    let enabled = *checker
        .skfolio
        .routing_enabled
        .get_or_init(|| routing_enabled(checker));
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
        let request = Edit::insertion(
            ".set_fit_request(implied_vol=True)".into(),
            covariance.end(),
        );
        report.fix = if enabled {
            Some(Fix::unsafe_edit(request))
        } else if call.range().contains_range(covariance.range()) {
            context_fix(checker, call, request)
        } else {
            None
        };
    }
    checker.emit(report);
}

#[cfg(feature = "typed")]
fn routing_enabled(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    semantic.bindings.iter().any(|binding| {
        let Some(import) = binding.as_any_import() else {
            return false;
        };
        if import.qualified_name().segments().first() != Some(&"sklearn") {
            return false;
        }
        binding.references().any(|id| {
            let reference = semantic.reference(id);
            let Some(node) = reference.expression_id() else {
                return false;
            };
            let Some(call) = semantic
                .expressions(node)
                .skip(1)
                .find(|e| !e.is_attribute_expr())
                .and_then(Expr::as_call_expr)
            else {
                return false;
            };
            call.func.range().contains_range(reference.range())
                && boolean(call, "enable_metadata_routing") == Some(true)
                && checker.with_eval_scope(reference.scope_id(), || {
                    matches!(
                        member(checker, &call.func, "sklearn"),
                        Some("set_config" | "config_context")
                    )
                })
        })
    })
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
        let prior = keyword(parent, "prior_estimator")?.as_call_expr()?;
        if skfolio(checker, &prior.func) != Some("EmpiricalPrior") {
            return None;
        }
        prior
    };
    let covariance = keyword(prior, "covariance_estimator")?.as_call_expr()?;
    (skfolio(checker, &covariance.func) == Some("ImpliedCovariance")).then_some(covariance)
}

#[cfg(feature = "typed")]
fn context_fix(checker: &Checker<'_>, call: &ExprCall, request: Edit) -> Option<Fix> {
    let stmt = checker.semantic().current_statement();
    if !matches!(stmt,Stmt::Expr(expr) if expr.value.range()==call.range())
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source())
    {
        return None;
    }
    let indent = own_line_indentation(checker, stmt)?;
    let unit = checker.stylist().indentation().as_str();
    let nl = checker.stylist().line_ending().as_str();
    let (_, import) = resolve_or_import(
        checker,
        ImportTarget::Member {
            module: "sklearn",
            member: "config_context",
        },
        call.start(),
    )?;
    let context = Edit::insertion(
        format!("with config_context(enable_metadata_routing=True):{nl}{indent}{unit}"),
        stmt.start(),
    );
    Some(Fix::unsafe_edits(
        context,
        import.into_iter().chain([request]),
    ))
}
