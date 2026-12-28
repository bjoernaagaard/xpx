use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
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
    let literal_fix = match low {
        Expr::UnaryOp(sign) if sign.op == UnaryOp::USub => sign.operand.is_number_literal_expr(),
        Expr::NumberLiteral(num) if is_zero_literal(&num.value, checker.slice(low)) => true,
        _ => return,
    };
    let replacement = if name == "choose_int" { "1" } else { "1e-4" };
    let fix = (literal_fix && !checker.indexer().comment_ranges().intersects(low.range()))
        .then(|| Fix::unsafe_edit(Edit::range_replacement(replacement.to_owned(), low.range())));
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

// Match Python integer and float zero literals (including `0.`, `.0`, `0_0`, `0x0`), without
// treating underflowing non-zero floats such as `1e-500` as zero.
fn is_zero_literal(value: &Number, raw: &str) -> bool {
    match value {
        Number::Int(n) => n.as_u64() == Some(0),
        Number::Float(_) => {
            let mantissa = raw.split_once(['e', 'E']).map_or(raw, |(base, _)| base);
            let mut has_zero = false;
            for b in mantissa.bytes() {
                match b {
                    b'0' => has_zero = true,
                    b'.' | b'_' => {}
                    _ => return false,
                }
            }
            has_zero
        }
        Number::Complex { .. } => false,
    }
}
