use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skrub/choose-log-nonpositive-low",
    name: "choose-log-nonpositive-low",
    pack: Pack::Skrub,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require a positive lower bound for logarithmic choices.",
};

const MESSAGE: &str = "choose_float and choose_int with log=True require low > 0 and raise ValueError for non-positive low. Use a strictly positive lower bound or drop log=True.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if !super::is_true(call, "log") {
        return;
    }
    let Some(low) = call.arguments.find_argument_value("low", 0) else {
        return;
    };
    match low {
        Expr::UnaryOp(sign) if sign.op == UnaryOp::USub => {}
        Expr::NumberLiteral(_) if decimal_zero(checker.slice(low)) => {}
        _ => return,
    }
    let replacement = if name == "choose_int" { "1" } else { "1e-4" };
    let fix = (!checker.indexer().comment_ranges().intersects(low.range()))
        .then(|| Fix::unsafe_edit(Edit::range_replacement(replacement.to_owned(), low.range())));
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

// Match decimal zeros including scientific notation, without treating underflow as zero.
fn decimal_zero(literal: &str) -> bool {
    if literal.contains('_') {
        return false;
    }
    let mantissa = literal
        .split_once(['e', 'E'])
        .map_or(literal, |(base, _)| base);
    let zeros = |digits: &str| !digits.is_empty() && digits.bytes().all(|b| b == b'0');
    match mantissa.split_once('.') {
        Some((whole, fraction)) => zeros(whole) && zeros(fraction),
        None => zeros(mantissa),
    }
}
