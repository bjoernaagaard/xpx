use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optbinning/invalid-monotonic-trend",
    name: "invalid-monotonic-trend",
    pack: Pack::Optbinning,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a valid optbinning monotonic_trend option such as \"ascending\", \"descending\", or \"auto\".",
};

const VALID_TRENDS: &[&str] = &[
    "auto",
    "auto_heuristic",
    "auto_asc_desc",
    "ascending",
    "descending",
    "concave",
    "convex",
    "peak",
    "valley",
    "peak_heuristic",
    "valley_heuristic",
];

pub(super) fn accepts(name: &str) -> bool {
    matches!(
        name,
        "OptimalBinning"
            | "ContinuousOptimalBinning"
            | "MulticlassOptimalBinning"
            | "OptimalPWBinning"
            | "ContinuousOptimalPWBinning"
            | "OptimalBinningSketch"
            | "SBOptimalBinning"
    )
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(kw) = call.arguments.find_keyword("monotonic_trend") else {
        return;
    };
    let Some(replacement) = replacement_for_invalid_trend(&kw.value) else {
        return;
    };
    let trend = checker.slice(&kw.value);
    let fix = (!checker.indexer().comment_ranges().intersects(kw.range())).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            replacement.to_owned(),
            kw.value.range(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "Invalid optbinning monotonic_trend={trend} raises ValueError at fit time. Use one of \"auto\", \"auto_heuristic\", \"auto_asc_desc\", \"ascending\", \"descending\", \"concave\", \"convex\", \"peak\", \"valley\", \"peak_heuristic\", \"valley_heuristic\", or None."
        ),
        fix,
    );
}

fn replacement_for_invalid_trend(expr: &Expr) -> Option<&'static str> {
    match expr {
        Expr::StringLiteral(lit) => {
            let value = lit.value.to_str();
            if VALID_TRENDS.contains(&value) {
                None
            } else if value == "increasing" {
                Some("\"ascending\"")
            } else if value == "decreasing" {
                Some("\"descending\"")
            } else {
                Some("\"auto\"")
            }
        }
        Expr::NumberLiteral(num) if matches!(num.value, Number::Int(_)) => Some("\"auto\""),
        Expr::UnaryOp(_) | Expr::BooleanLiteral(_) => Some("\"auto\""),
        _ => None,
    }
}
