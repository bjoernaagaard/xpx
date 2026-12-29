use ruff_diagnostics::Fix;
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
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

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str, vine_available: bool) {
    if name == "Random" {
        checker.report_fact(
            &RULE,
            call.range(),
            GLOBAL,
            None,
            Evidence::note(call.func.range(), "skfolio Random uses global randomness"),
        );
        return;
    }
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
    let edit = if name == "SyntheticData" {
        if vine_available {
            super::set_option(checker, call, existing, key, "VineCopula(random_state=0)")
        } else {
            None
        }
    } else {
        super::set_option(checker, call, existing, key, "0")
    };
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        edit.map(Fix::unsafe_edit),
        Evidence::note(
            call.func.range(),
            "Randomized skfolio constructor with default randomness",
        ),
    );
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
