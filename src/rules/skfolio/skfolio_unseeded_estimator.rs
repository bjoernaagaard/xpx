use ruff_diagnostics::Fix;
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-unseeded-estimator",
    name: "skfolio-unseeded-estimator",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check reproducibility settings for randomized skfolio estimators.",
};

const RANDOM_STATE: &str =
    "Set random_state= explicitly to reproduce this skfolio estimator's random draws.";
const SEED: &str = "Set seed= explicitly to reproduce this skfolio estimator's random draws.";
const DISTRIBUTION: &str =
    "For reproducible skfolio SyntheticData, pass a distribution_estimator configured with a seed.";
const GLOBAL: &str = "skfolio Random uses NumPy's global random state. For reproducibility, seed that state before fit or supply deterministic portfolio weights.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let (key, position, message) = match name {
        "VineCopula" => ("random_state", Some(11), RANDOM_STATE),
        "MultipleRandomizedCV" => ("random_state", Some(4), RANDOM_STATE),
        "OnlineRandomizedSearch" => ("random_state", None, RANDOM_STATE),
        "BootstrapMuUncertaintySet" | "BootstrapCovarianceUncertaintySet" => {
            ("seed", Some(5), SEED)
        }
        "SyntheticData" => ("distribution_estimator", Some(0), DISTRIBUTION),
        _ => return,
    };
    let args = &call.arguments;
    if args.iter_source_order().any(ArgOrKeyword::is_variadic)
        || position.is_some_and(|p| args.find_positional(p).is_some())
        || (name != "SyntheticData" && is_default(checker, call))
    {
        return;
    }
    let existing = args.find_keyword(key).map(|k| &k.value);
    if existing.is_some_and(|value| !value.is_none_literal_expr()) {
        return;
    }
    let fix = if name == "SyntheticData" {
        seeded_distribution(checker, call, existing)
    } else {
        super::set_option(checker, call, existing, key, "0").map(Fix::unsafe_edit)
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn is_default(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Some(Expr::Call(parent)) = checker.semantic().current_expression_parent() else {
        return false;
    };
    parent
        .arguments
        .find_keyword("default")
        .is_some_and(|kw| kw.value.range() == call.range())
        && checker.resolves_unambiguously_to_module(&parent.func, "skfolio")
        && checker
            .semantic()
            .resolve_qualified_name(&parent.func)
            .is_some_and(|q| q.segments().last() == Some(&"check_estimator"))
}

fn seeded_distribution(
    checker: &Checker<'_>,
    call: &ExprCall,
    existing: Option<&Expr>,
) -> Option<Fix> {
    let (ctor, import) = resolve_or_import(
        checker,
        ImportTarget::Member {
            module: "skfolio.distribution",
            member: "VineCopula",
        },
        call.start(),
    )?;
    let edit = super::set_option(
        checker,
        call,
        existing,
        "distribution_estimator",
        &format!("{ctor}(random_state=0)"),
    )?;
    Some(Fix::unsafe_edits(edit, import))
}

// Random uses NumPy's global state. Inspect import references once for the whole module.
pub fn check_global_seed(checker: &mut Checker<'_>) {
    let semantic = checker.semantic();
    let mut random = Vec::new();
    for binding in semantic.bindings.iter() {
        let Some(import) = binding.as_any_import() else {
            continue;
        };
        let [root @ ("numpy" | "skfolio"), ..] = import.qualified_name().segments() else {
            continue;
        };
        for id in binding.references() {
            let reference = semantic.reference(id);
            let Some(node) = reference.expression_id() else {
                continue;
            };
            let Some(call) = semantic
                .expressions(node)
                .skip(1)
                .find(|e| !e.is_attribute_expr())
                .and_then(Expr::as_call_expr)
            else {
                continue;
            };
            if !call.func.range().contains_range(reference.range())
                || !checker.with_eval_scope(reference.scope_id(), || {
                    checker.resolves_unambiguously_to_module(&call.func, root)
                })
            {
                continue;
            }
            if semantic.matches_qualified_name(&call.func, &["numpy", "random", "seed"]) {
                return;
            }
            if semantic
                .resolve_qualified_name(&call.func)
                .is_some_and(|q| matches!(q.segments(), ["skfolio", .., "Random"]))
            {
                random.push(call.range());
            }
        }
    }
    random.sort_unstable_by_key(Ranged::start);
    for range in random {
        checker.report(&RULE, range, GLOBAL);
    }
}
