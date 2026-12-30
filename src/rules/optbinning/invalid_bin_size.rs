use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optbinning/invalid-bin-size",
    name: "invalid-bin-size",
    pack: Pack::Optbinning,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep optbinning min_bin_size/min_prebin_size in (0, 0.5] and max_bin_size in (0, 1.0].",
};

pub(super) fn accepts(name: &str) -> bool {
    matches!(
        name,
        "OptimalBinning"
            | "ContinuousOptimalBinning"
            | "MulticlassOptimalBinning"
            | "BinningProcess"
            | "BinningProcessSketch"
            | "OptimalPWBinning"
            | "ContinuousOptimalPWBinning"
            | "SBOptimalBinning"
    )
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let bad_min: Vec<&Keyword> = call
        .arguments
        .keywords
        .iter()
        .filter(|kw| {
            matches!(kw.arg.as_deref(), Some("min_bin_size" | "min_prebin_size"))
                && is_invalid_min_size(&kw.value)
        })
        .collect();

    if let Some(first) = bad_min.first() {
        let param = first.arg.as_deref().unwrap_or("min_bin_size");
        let val = checker.slice(&first.value);
        let comments = checker.indexer().comment_ranges();
        let fix = bad_min
            .iter()
            .all(|kw| !comments.intersects(kw.range()))
            .then(|| {
                let mut edits = bad_min
                    .iter()
                    .map(|kw| Edit::range_replacement("0.05".to_owned(), kw.value.range()));
                let first_edit = edits.next()?;
                Some(Fix::unsafe_edits(first_edit, edits))
            })
            .flatten();
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            format!(
                "optbinning {param}={val} is out of range and raises ValueError at fit time. Express min_bin_size and min_prebin_size as fractions in (0, 0.5] (for example 0.05 for 5%)."
            ),
            fix,
        );
    }

    if let Some(max_kw) = call.arguments.find_keyword("max_bin_size")
        && is_invalid_max_size(&max_kw.value)
    {
        let val = checker.slice(&max_kw.value);
        let fix = (!checker
            .indexer()
            .comment_ranges()
            .intersects(max_kw.range()))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                "1.0".to_owned(),
                max_kw.value.range(),
            ))
        });
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            format!(
                "optbinning max_bin_size={val} is out of range and raises ValueError at fit time. Express max_bin_size as a fraction in (0, 1.0]."
            ),
            fix,
        );
    }
}

fn is_invalid_min_size(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(_) => true,
            Number::Float(f) => *f <= 0.0 || *f > 0.5,
            Number::Complex { .. } => false,
        },
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub,
        _ => false,
    }
}

fn is_invalid_max_size(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(i) => *i != 1,
            Number::Float(f) => *f <= 0.0 || *f > 1.0,
            Number::Complex { .. } => false,
        },
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub,
        _ => false,
    }
}
