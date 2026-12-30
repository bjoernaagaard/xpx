use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::statsmodels::StatsmodelsCallee;

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/ols-ignored-weights",
    name: "ols-ignored-weights",
    pack: Pack::Statsmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Statsmodels OLS ignores weights; use WLS or drop weights.",
};

pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, callee: StatsmodelsCallee<'_>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(weights) = call.arguments.find_keyword("weights") else {
        return;
    };

    let message = "Statsmodels OLS ignores weights. Use WLS with inverse-variance weights for a weighted fit, or remove weights for an unweighted fit.";
    let fix = build_ols_to_wls_fix(checker, call, callee);
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        Evidence::note(
            weights.range(),
            "Explicit weights argument to statsmodels OLS",
        ),
    );
}

fn build_ols_to_wls_fix(
    checker: &Checker<'_>,
    call: &ExprCall,
    callee: StatsmodelsCallee<'_>,
) -> Option<Fix> {
    match callee {
        StatsmodelsCallee::FromFormula("OLS") => {
            let Expr::Attribute(from_formula) = call.func.as_ref() else {
                return None;
            };
            rewrite_target_expr(checker, &from_formula.value, "statsmodels.api", "WLS")
        }
        StatsmodelsCallee::Function("OLS") => {
            // `OLS(y, X, missing, ...)` vs `WLS(y, X, weights, ...)`: a 3rd positional arg or
            // `*args` would bind `weights` twice after rewriting `OLS` to `WLS`.
            if call.arguments.args.len() >= 3
                || call.arguments.args.iter().any(Expr::is_starred_expr)
            {
                return None;
            }
            rewrite_target_expr(checker, &call.func, "statsmodels.api", "WLS")
        }
        StatsmodelsCallee::Function("ols") => {
            rewrite_target_expr(checker, &call.func, "statsmodels.formula.api", "wls")
        }
        _ => None,
    }
}

fn rewrite_target_expr(
    checker: &Checker<'_>,
    target: &Expr,
    module: &str,
    replacement: &str,
) -> Option<Fix> {
    match target {
        Expr::Attribute(attr) => Some(Fix::unsafe_edit(Edit::range_replacement(
            replacement.to_string(),
            attr.attr.range(),
        ))),
        Expr::Name(_) => {
            let (resolved, import_edit) = resolve_or_import(
                checker,
                ImportTarget::Member {
                    module,
                    member: replacement,
                },
                target.start(),
            )?;
            let edit = Edit::range_replacement(resolved.into_owned(), target.range());
            Some(Fix::unsafe_edits(edit, import_edit))
        }
        _ => None,
    }
}
