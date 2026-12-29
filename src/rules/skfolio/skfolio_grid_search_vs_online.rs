use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-grid-search-vs-online",
    name: "skfolio-grid-search-vs-online",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Consider online search for an expanding WalkForward evaluation.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, evidence, has_layout, keyword, member, origin, skfolio};
#[cfg(feature = "typed")]
use crate::{
    checker::Checker,
    edits::{ImportTarget, resolve_or_import},
};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::ExprCall;
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(cv) = keyword(call, "cv").and_then(|cv| origin(checker, cv)) else {
        return;
    };
    if boolean(cv, "expand_train") != Some(true)
        || skfolio(checker, &cv.func) != Some("WalkForward")
        || member(checker, &call.func, "sklearn").is_none()
    {
        return;
    }
    let Some(model) = call.arguments.find_argument_value("estimator", 0) else {
        return;
    };
    let func = origin(checker, model).map_or(model, |c| &c.func);
    if !matches!(
        skfolio(checker, func),
        Some(
            "MeanRisk"
                | "MaximumDiversification"
                | "BenchmarkTracker"
                | "HierarchicalRiskParity"
                | "SchurComplementary"
        )
    ) {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        call.range(),
        "Consider skfolio OnlineGridSearch or OnlineRandomizedSearch for an expanding WalkForward search with an incrementally updatable estimator.",
        func,
    );
    report.evidence.push(evidence(checker, &cv.func));
    report.fix = online_search(checker, call, cv);
    checker.emit(report);
}

#[cfg(feature = "typed")]
fn online_search(checker: &Checker<'_>, call: &ExprCall, cv: &ExprCall) -> Option<Fix> {
    let option = call.arguments.find_keyword("cv")?;
    let train = cv.arguments.find_argument_value("train_size", 1)?;
    let test = cv.arguments.find_argument_value("test_size", 0)?;
    if cv.arguments.len() != 3
        || call.arguments.len() != 3
        || call
            .arguments
            .find_argument_value("param_grid", 1)
            .is_none()
        || !train.is_number_literal_expr()
        || !test.is_number_literal_expr()
        || has_layout(checker, option.range())
    {
        return None;
    }
    let (_, import) = resolve_or_import(
        checker,
        ImportTarget::Member {
            module: "skfolio.model_selection",
            member: "OnlineGridSearch",
        },
        call.start(),
    )?;
    let sizes = format!(
        "warmup_size={}, test_size={}",
        checker.slice(train),
        checker.slice(test)
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement("OnlineGridSearch".into(), call.func.range()),
        import
            .into_iter()
            .chain([Edit::range_replacement(sizes, option.range())]),
    ))
}
