use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/column-capper-fraction",
    name: "column-capper-fraction",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "`ColumnCapper` takes percentiles from 0 to 100.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(range) = call.arguments.find_argument_value("quantile_range", 0) else {
        return;
    };
    let values = match range {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        _ => return,
    };
    let [low, high] = values else { return };
    let Some(lower) = percent(checker.slice(low), false) else {
        return;
    };
    let Some(upper) = percent(checker.slice(high), true) else {
        return;
    };
    let fix = Fix::unsafe_edits(
        Edit::range_replacement(lower, low.range()),
        [Edit::range_replacement(upper, high.range())],
    );
    let message = "ColumnCapper reads quantile_range in percent, so this range caps at percentiles below 1. On 10,000 normal values (0.05, 0.95) changed 9,910 of them, where (5, 95) changed 1,000. Multiply both numbers by 100.";
    checker.report_with_fix(&RULE, range.range(), message, fix);
}

// Move the decimal point in the literal so the edit preserves decimal precision.
fn percent(value: &str, upper: bool) -> Option<String> {
    if value == "0" && !upper {
        return Some("0".into());
    }
    if upper
        && (value == "1"
            || value
                .strip_prefix("1.")
                .is_some_and(|tail| tail.bytes().all(|b| b == b'0')))
    {
        return Some("100".into());
    }
    let digits = value
        .strip_prefix("0.")
        .or_else(|| value.strip_prefix('.'))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.bytes().all(|b| b == b'0') {
        return Some("0".into());
    }
    if digits.len() == 1 {
        return Some(format!("{digits}0"));
    }
    let (whole, rest) = digits.split_at(2);
    let whole = whole.strip_prefix('0').unwrap_or(whole);
    if rest.is_empty() {
        Some(whole.into())
    } else {
        Some(format!("{whole}.{rest}"))
    }
}
