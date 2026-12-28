use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::quantile_forest::set_keyword;

pub static RULE: RuleMeta = RuleMeta {
    id: "quantile_forest/oob-without-bootstrap",
    name: "oob-without-bootstrap",
    pack: Pack::QuantileForest,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `bootstrap=True` when `oob_score` is enabled on quantile forest regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, ctor: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(oob_kw) = call.arguments.find_keyword("oob_score") else {
        return;
    };
    if is_false(&oob_kw.value) {
        return;
    }

    let bootstrap_kw = call.arguments.find_keyword("bootstrap");
    let message = match ctor {
        "RandomForestQuantileRegressor" => {
            if !bootstrap_kw.is_some_and(|kw| is_false(&kw.value)) {
                return;
            }
            "Out-of-bag estimation requires bootstrap=True; RandomForestQuantileRegressor raises ValueError when bootstrap=False and oob_score is enabled. Set bootstrap=True or oob_score=False."
        }
        "ExtraTreesQuantileRegressor" => {
            let has_kwargs_splat = call.arguments.keywords.iter().any(|kw| kw.arg.is_none());
            if has_kwargs_splat || bootstrap_kw.is_some_and(|kw| !is_false(&kw.value)) {
                return;
            }
            "ExtraTreesQuantileRegressor defaults to bootstrap=False and raises ValueError when oob_score is enabled without bootstrap=True. Pass bootstrap=True or disable oob_score."
        }
        _ => return,
    };

    if let Some(edit) = set_keyword(checker, &call.arguments, "bootstrap", "True") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}

fn is_false(expr: &Expr) -> bool {
    matches!(expr, Expr::BooleanLiteral(b) if !b.value)
}
