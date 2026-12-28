use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::optbinning_member;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optbinning/continuous-binning-woe-metric",
    name: "continuous-binning-woe-metric",
    pack: Pack::Optbinning,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not pass WoE/event_rate metric to ContinuousOptimalBinning transform.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if !matches!(attr.attr.as_str(), "transform" | "fit_transform") {
        return;
    }
    let Some(metric_kw) = call.arguments.find_keyword("metric") else {
        return;
    };
    let Expr::StringLiteral(metric_lit) = &metric_kw.value else {
        return;
    };
    if !matches!(metric_lit.value.to_str(), "woe" | "event_rate" | "mean_woe") {
        return;
    }
    if !is_continuous_binner(checker, &attr.value) {
        return;
    }

    let fix = (!checker
        .indexer()
        .comment_ranges()
        .intersects(metric_kw.range()))
    .then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            "\"mean\"".to_owned(),
            metric_kw.value.range(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "ContinuousOptimalBinning does not support metric=\"woe\" (Weight of Evidence is for binary targets only) and raises ValueError. Pass metric=\"mean\", \"indices\", or \"bins\".",
        fix,
    );
}

fn is_continuous_binner<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_continuous_binner_expr(checker, expr)
        || checker.all_assignments_match(expr, |rhs| is_continuous_binner_expr(checker, rhs))
}

fn is_continuous_binner_expr<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    if is_continuous_ctor_func(checker, &call.func) {
        return true;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    let Expr::Call(inner) = attr.value.as_ref() else {
        return false;
    };
    is_continuous_ctor_func(checker, &inner.func)
}

fn is_continuous_ctor_func<'a>(checker: &Checker<'a>, func: &'a Expr) -> bool {
    matches!(
        optbinning_member(checker, func),
        Some(
            "ContinuousOptimalBinning"
                | "ContinuousOptimalPWBinning"
                | "ContinuousOptimalBinning2D"
        )
    )
}
