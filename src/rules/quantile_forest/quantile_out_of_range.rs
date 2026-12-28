use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "quantile_forest/quantile-out-of-range",
    name: "quantile-out-of-range",
    pack: Pack::QuantileForest,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require quantiles in `[0, 1]` instead of percentages or negative numbers.",
};

pub fn check_ctor<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    check_kwarg(
        checker,
        call,
        "default_quantiles",
        "Quantiles in quantile-forest must lie in [0, 1], not percentages; values outside [0, 1] raise ValueError. Convert percentages (for example 50 -> 0.5).",
    );
}

pub fn check_method<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    check_kwarg(
        checker,
        call,
        "quantiles",
        "Quantiles passed to predict() or score() must lie in [0, 1], not percentages; values outside [0, 1] raise ValueError. Convert percentages (for example [10, 50, 90] -> [0.1, 0.5, 0.9]).",
    );
}

fn check_kwarg<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, kw_name: &str, message: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword(kw_name) else {
        return;
    };
    if !has_out_of_range_quantile(&kw.value) {
        return;
    }

    if let Some(fix) = percent_to_fraction_fix(&kw.value) {
        checker.report_with_fix(&RULE, call.range(), message, fix);
    } else {
        checker.report(&RULE, call.range(), message);
    }
}

fn has_out_of_range_quantile(expr: &Expr) -> bool {
    match expr {
        Expr::List(list) => list.elts.iter().any(is_out_of_range_quantile),
        Expr::Tuple(tuple) => tuple.elts.iter().any(is_out_of_range_quantile),
        _ => is_out_of_range_quantile(expr),
    }
}

fn is_out_of_range_quantile(expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary) => match unary.op {
            UnaryOp::USub => true,
            UnaryOp::UAdd => is_out_of_range_quantile(&unary.operand),
            _ => false,
        },
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(int) => int.as_u64().is_none_or(|v| v > 1),
            Number::Float(val) => *val > 1.0 || *val < 0.0,
            Number::Complex { .. } => false,
        },
        _ => false,
    }
}

fn percent_to_fraction_fix(expr: &Expr) -> Option<Fix> {
    match expr {
        Expr::List(list) => sequence_percent_fix(&list.elts),
        Expr::Tuple(tuple) => sequence_percent_fix(&tuple.elts),
        _ => {
            let (replacement, gt_one) = convert_percent_scalar(expr)?;
            gt_one.then(|| Fix::unsafe_edit(Edit::range_replacement(replacement, expr.range())))
        }
    }
}

fn sequence_percent_fix(elts: &[Expr]) -> Option<Fix> {
    if elts.is_empty() {
        return None;
    }
    let mut edits = Vec::with_capacity(elts.len());
    let mut any_gt_one = false;
    for elt in elts {
        let (replacement, gt_one) = convert_percent_scalar(elt)?;
        any_gt_one |= gt_one;
        edits.push(Edit::range_replacement(replacement, elt.range()));
    }
    if !any_gt_one {
        return None;
    }
    let mut iter = edits.into_iter();
    let first = iter.next()?;
    Some(Fix::unsafe_edits(first, iter))
}

/// Convert a non-negative percentage literal in `{0} ∪ [1, 100]` to a `[0, 1]` fraction string.
/// Returns `(formatted, is_strictly_gt_one)`.
fn convert_percent_scalar(expr: &Expr) -> Option<(String, bool)> {
    let inner = match expr {
        Expr::UnaryOp(unary) if unary.op == UnaryOp::UAdd => &unary.operand,
        _ => expr,
    };
    let Expr::NumberLiteral(num) = inner else {
        return None;
    };
    match &num.value {
        Number::Int(int) => {
            let v = int.as_u64()?;
            if v > 100 {
                return None;
            }
            let formatted = match v {
                0 => "0.0".to_string(),
                100 => "1.0".to_string(),
                _ => format!("0.{v:02}").trim_end_matches('0').to_string(),
            };
            Some((formatted, v > 1))
        }
        Number::Float(val) => {
            if !val.is_finite() || *val < 0.0 || *val > 100.0 {
                return None;
            }
            if *val > 0.0 && *val < 1.0 {
                return None;
            }
            let formatted = if *val <= 0.0 {
                "0.0".to_string()
            } else if (*val - 100.0).abs() <= f64::EPSILON {
                "1.0".to_string()
            } else {
                let scaled = *val / 100.0;
                let s = scaled.to_string();
                if s.contains('.') { s } else { format!("{s}.0") }
            };
            Some((formatted, *val > 1.0))
        }
        Number::Complex { .. } => None,
    }
}
