use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, UnaryOp};
use ruff_text_size::Ranged;
use ruff_text_size::TextSize;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/soft-dtw-negative-gamma",
    name: "soft-dtw-negative-gamma",
    pack: Pack::Tslearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use nonnegative gamma for Soft-DTW.",
};

const MESSAGE: &str = "Negative gamma in Soft-DTW flips the sign inside softmin and produces NaN distances in tslearn. Pass a non-negative smoothing parameter (gamma > 0, or gamma=0 for hard DTW squared).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(gamma) = call.arguments.find_keyword("gamma") else {
        return;
    };
    if let Expr::UnaryOp(sign) = &gamma.value
        && sign.op == UnaryOp::USub
    {
        let fix = sign.operand.is_number_literal_expr().then(|| {
            Fix::unsafe_edit(Edit::deletion(
                sign.start(),
                sign.start() + TextSize::new(1),
            ))
        });
        checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
    }
}
