use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/deprecated-in-skfolio",
    name: "deprecated-in-skfolio",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace deprecated skfolio imports, annualization options and sorting APIs.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, guarded, keyword, migration, origin, skfolio};
#[cfg(feature = "typed")]
use crate::{
    checker::Checker,
    diagnostic::{Evidence, Fact},
    edits::remove_keyword_argument,
};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{ArgOrKeyword, ExprAttribute, ExprCall, StmtImportFrom};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;
#[cfg(feature = "typed")]
use ty_python_semantic::{HasType, types::Type};

#[cfg(feature = "typed")]
pub fn check_import(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    let Some(module) = &import.module else {
        return;
    };
    if import.level != 0
        || !matches!(
            module.as_str(),
            "skfolio.optimization.cluster" | "skfolio.optimization.cluster.hierarchical"
        )
        || guarded(checker, import)
    {
        return;
    }
    let Some(facts) = checker.facts() else {
        return;
    };
    if facts.provider().is_shadowed("skfolio") {
        return;
    }
    let mut report = checker.diagnostic(&RULE, import.range(), "The old hierarchical skfolio export raises FutureWarning. Import the optimizer from skfolio.optimization.hierarchical.");
    // The two legacy modules export different subsets. Never move a name
    // just because a sibling in the same import resolved.
    let mut can_move = true;
    for alias in &import.names {
        if alias.name.as_str() == "BaseHierarchicalOptimization" {
            continue;
        }
        if !super::skfolio_base_hierarchical_check::hierarchical(alias.name.as_str())
            || (module.as_str() == "skfolio.optimization.cluster.hierarchical"
                && alias.name.as_str() == "NestedClustersOptimization")
            || !matches!(
                alias.inferred_type(facts.provider().model()),
                Some(Type::ClassLiteral(_))
            )
        {
            can_move = false;
            continue;
        }
        let proof = facts
            .provider()
            .callable_evidence(alias, Some(format!("Imported from {module}")));
        if !matches!(proof.matched_fqns.as_slice(), [class]
            if class.name == alias.name.as_str()
                && (class.module == "skfolio.optimization.hierarchical"
                    || class.module.starts_with("skfolio.optimization.hierarchical.")))
        {
            can_move = false;
            continue;
        }
        report
            .evidence
            .push(Evidence::new(alias.name.range(), Fact::Type(proof)));
    }
    if report.evidence.is_empty() {
        return;
    }
    let target = "skfolio.optimization.hierarchical";
    if report.evidence.len() == import.names.len() {
        report.fix = Some(migration(
            checker,
            Edit::range_replacement(target.into(), module.range()),
        ));
    } else if can_move && !super::typed::has_layout(checker, import.range()) {
        // The base still lives in the deprecated module. Preserve aliases and
        // suite boundaries, including one-line if statements.
        let (old, new): (Vec<_>, Vec<_>) = import
            .names
            .iter()
            .partition(|a| a.name.as_str() == "BaseHierarchicalOptimization");
        let names = |aliases: Vec<&ruff_python_ast::Alias>| {
            aliases
                .into_iter()
                .map(|a| checker.slice(a))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let replacement = format!(
            "from {module} import {}; from {target} import {}",
            names(old),
            names(new)
        );
        report.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
            replacement,
            import.range(),
        )));
    }
    checker.emit_variant(
        report,
        RULE.since("1.14.4").replacement(super::typed::CURRENT),
    );
}

#[cfg(feature = "typed")]
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name == "non_denominated_sort" {
        if call.func.is_name_expr()
            && skfolio(checker, &call.func).is_some()
            && !guarded(checker, call)
        {
            checker.emit_variant(
                diagnostic(
                    checker,
                    &RULE,
                    call.range(),
                    "skfolio's non_denominated_sort raises FutureWarning. Call non_dominated_sort.",
                    &call.func,
                ),
                RULE.since("1.14.4"),
            );
        }
        return;
    }
    let Some(old) = call.arguments.find_keyword("annualized_factor") else {
        return;
    };
    if old.value.is_none_literal_expr()
        || guarded(checker, call)
        || skfolio(checker, &call.func).is_none()
    {
        return;
    }
    let position = match name {
        "Portfolio" => 8,
        "MultiPeriodPortfolio" => 4,
        _ => 1,
    };
    let report = if let Some(new) = keyword(call, "annualization_factor") {
        if super::number(&old.value).is_none() || super::number(new).is_none() {
            return;
        }
        let mut report = diagnostic(
            checker,
            &RULE,
            call.range(),
            "skfolio raises ValueError when both annualized_factor and annualization_factor are set. Pass annualization_factor alone.",
            &call.func,
        );
        report.severity = Severity::Error;
        report.fix =
            remove_keyword_argument(&call.arguments, old, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit);
        report
    } else {
        if call.arguments.find_positional(position).is_some()
            || call
                .arguments
                .iter_source_order()
                .any(ArgOrKeyword::is_variadic)
        {
            return;
        }
        let Some(arg) = &old.arg else {
            return;
        };
        let mut report = diagnostic(
            checker,
            &RULE,
            old.range(),
            "The annualized_factor keyword raises FutureWarning in skfolio. Use annualization_factor.",
            &call.func,
        );
        report.fix = Some(migration(
            checker,
            Edit::range_replacement("annualization_factor".into(), arg.range()),
        ));
        report
    };
    checker.emit_variant(
        report,
        RULE.since("1.14.4").replacement(super::typed::CURRENT),
    );
}

#[cfg(feature = "typed")]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    let Some(call) = origin(checker, &attr.value) else {
        return;
    };
    if guarded(checker, attr)
        || !matches!(
            skfolio(checker, &call.func),
            Some("Portfolio" | "MultiPeriodPortfolio")
        )
    {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        attr.range(),
        "Portfolio.annualized_factor raises FutureWarning in skfolio. Use annualization_factor.",
        &call.func,
    );
    report.fix = Some(migration(
        checker,
        Edit::range_replacement("annualization_factor".into(), attr.attr.range()),
    ));
    checker.emit_variant(
        report,
        RULE.since("1.14.4").replacement(super::typed::CURRENT),
    );
}

#[cfg(feature = "typed")]
pub fn check_sort<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
    if guarded(checker, call) {
        return;
    }
    let (func, message) = if skfolio(checker, &call.func) == Some("non_denominated_sort")
        && checker
            .semantic()
            .matches_qualified_name(&method.value, &["skfolio", "utils", "sorting"])
    {
        (
            &call.func,
            "skfolio's non_denominated_sort raises FutureWarning. Call non_dominated_sort.",
        )
    } else if let Some(population) = origin(checker, &method.value)
        && skfolio(checker, &population.func) == Some("Population")
    {
        (
            &population.func,
            "skfolio's Population.non_denominated_sort raises FutureWarning. Call non_dominated_sort.",
        )
    } else {
        return;
    };
    let mut report = diagnostic(checker, &RULE, call.range(), message, func);
    report.fix = Some(migration(
        checker,
        Edit::range_replacement("non_dominated_sort".into(), method.attr.range()),
    ));
    checker.emit_variant(
        report,
        RULE.since("1.14.4").replacement(super::typed::CURRENT),
    );
}
