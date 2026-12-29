use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-hierarchical-seriation",
    name: "skfolio-hierarchical-seriation",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Migrate hierarchical optimizers to seriation estimators.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, guarded, import_fix, keyword, migration, origin, skfolio};
#[cfg(feature = "typed")]
use crate::{checker::Checker, edits::remove_keyword_argument};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{ExprAttribute, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(old) = call
        .arguments
        .find_keyword("hierarchical_clustering_estimator")
    else {
        return;
    };
    if old.value.is_none_literal_expr()
        || guarded(checker, call)
        || skfolio(checker, &call.func).is_none()
    {
        return;
    }
    let report = if let Some(new) = keyword(call, "seriation_estimator")
        && !new.is_none_literal_expr()
    {
        let mut report = diagnostic(
            checker,
            &RULE,
            call.range(),
            "skfolio HRP and Schur raise ValueError at fit when both ordering estimators are set. Pass only seriation_estimator.",
            &call.func,
        );
        report.severity = Severity::Error;
        report.fix =
            remove_keyword_argument(&call.arguments, old, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit);
        report
    } else {
        let mut report = diagnostic(
            checker,
            &RULE,
            old.range(),
            "skfolio HRP and Schur raise FutureWarning at fit for hierarchical_clustering_estimator. Put the clustering estimator inside HierarchicalSeriation.",
            &call.func,
        );
        if keyword(call, "seriation_estimator").is_none() {
            let replacement = format!(
                "seriation_estimator=HierarchicalSeriation({})",
                checker.slice(old)
            );
            report.fix = import_fix(
                checker,
                "skfolio.seriation",
                "HierarchicalSeriation",
                Edit::range_replacement(replacement, old.range()),
            );
        }
        report
    };
    checker.emit_variant(report, RULE.since("1.14.4"));
}

#[cfg(feature = "typed")]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    let Some(call) = origin(checker, &attr.value) else {
        return;
    };
    let model = if let Some(method) = call.func.as_attribute_expr()
        && method.attr.as_str() == "fit"
    {
        let Some(model) = origin(checker, &method.value) else {
            return;
        };
        model
    } else {
        call
    };
    if !matches!(
        skfolio(checker, &model.func),
        Some("HierarchicalRiskParity" | "SchurComplementary")
    ) || guarded(checker, attr)
    {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        attr.range(),
        "On a fitted skfolio HRP or Schur with hierarchical seriation, hierarchical_clustering_estimator_ raises FutureWarning. Read seriation_estimator_.hierarchical_clustering_estimator_.",
        &model.func,
    );
    let edit = Edit::insertion("seriation_estimator_.".into(), attr.attr.start());
    let known = keyword(model, "seriation_estimator").is_none_or(|value| {
        value.is_none_literal_expr()
            || value
                .as_call_expr()
                .is_some_and(|c| skfolio(checker, &c.func) == Some("HierarchicalSeriation"))
    });
    report.fix = Some(
        if known
            && !model
                .arguments
                .iter_source_order()
                .any(ruff_python_ast::ArgOrKeyword::is_variadic)
        {
            migration(checker, edit)
        } else {
            Fix::unsafe_edit(edit)
        },
    );
    checker.emit_variant(
        report,
        RULE.since("1.14.4").replacement(super::typed::CURRENT),
    );
}
