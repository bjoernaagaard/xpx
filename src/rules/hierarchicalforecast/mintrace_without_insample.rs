use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::coreforecast::has_unpacking;
use crate::rules::hierarchicalforecast::hf_callable;

pub static RULE: RuleMeta = RuleMeta {
    id: "hierarchicalforecast/mintrace-without-insample",
    name: "mintrace-without-insample",
    pack: Pack::Hierarchicalforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "MinTrace shrinkage reconciliation requires in-sample residuals via Y_df.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) || has_unpacking(&call.arguments) {
        return;
    }

    // Skip when Y_df is provided positionally (4th arg) or as a non-None keyword, or temporal reconciliation.
    if call.arguments.args.len() >= 4 {
        return;
    }
    if let Some(kw) = call.arguments.find_keyword("Y_df")
        && !matches!(kw.value, Expr::NoneLiteral(_))
    {
        return;
    }
    if let Some(kw) = call.arguments.find_keyword("temporal")
        && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value)
    {
        return;
    }

    let is_shrinkage = is_shrinkage_reconciler(checker, receiver)
        || checker.all_assignments_match(receiver, |rhs| is_shrinkage_reconciler(checker, rhs));
    if !is_shrinkage {
        return;
    }

    checker.report(
        &RULE,
        call.range(),
        "This MinTrace method needs in-sample residuals to estimate forecast error covariance. Pass Y_df with the observed targets and the fitted values of the base models.",
    );
}

fn is_shrinkage_reconciler<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(ctor) = expr else {
        return false;
    };
    if hf_callable(checker, &ctor.func) != Some("HierarchicalReconciliation") {
        return false;
    }
    let Some(reconcilers) = ctor.arguments.find_argument_value("reconcilers", 0) else {
        return false;
    };
    let elts = match reconcilers {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        _ => return false,
    };
    elts.iter().any(|elt| is_mintrace_shrink(checker, elt))
}

fn is_mintrace_shrink<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    if hf_callable(checker, &call.func) != Some("MinTrace") {
        return false;
    }
    matches!(
        call.arguments.find_argument_value("method", 0),
        Some(Expr::StringLiteral(method)) if method.value.to_str() == "mint_shrink"
    )
}
