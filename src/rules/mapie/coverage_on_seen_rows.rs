use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{assigned_calls, member, previous_calls};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/coverage-on-seen-rows",
    name: "coverage-on-seen-rows",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Measure prediction coverage on held-out rows.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let (Some(attr), Some(Expr::Name(rows))) =
        (call.func.as_attribute_expr(), call.arguments.args.first())
    else {
        return;
    };
    let Some(model) = attr.value.as_name_expr() else {
        return;
    };
    if !scored(checker, call) {
        return;
    }
    for (names, severity, action) in [
        (&["fit", "fit_conformalize"][..], Severity::Error, "fitted"),
        (&["conformalize"][..], Severity::Warning, "conformalized"),
    ] {
        let seen = previous_calls(checker, &call.arguments.args[0], |expr| {
            let Some(earlier) = expr.as_call_expr() else {
                return false;
            };
            let Some(method) = earlier.func.as_attribute_expr() else {
                return false;
            };
            names.contains(&method.attr.as_str())
                && method.value.as_name_expr().is_some_and(|m| {
                    m.id == model.id
                        && checker.semantic().resolve_name(m)
                            == checker.semantic().resolve_name(model)
                })
                && matches!(earlier.arguments.args.first(),Some(Expr::Name(n)) if n.id==rows.id)
        });
        if seen {
            checker.report_full(&RULE,severity,call.range(),format!("{} was {action} on {}. Measure coverage on rows held out from fitting and conformalization.",model.id,rows.id),None);
        }
    }
}

fn scored<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    let metric = |c: &'a ExprCall| {
        matches!(
            member(checker, &c.func),
            Some(
                "regression_coverage_score"
                    | "classification_coverage_score"
                    | "regression_ssc"
                    | "classification_ssc"
                    | "regression_ssc_score"
                    | "classification_ssc_score"
                    | "regression_mwi_score"
                    | "hsic"
            )
        )
    };
    checker
        .semantic()
        .current_expressions()
        .skip(1)
        .filter_map(Expr::as_call_expr)
        .any(metric)
        || assigned_calls(checker, call, 1).any(metric)
}
