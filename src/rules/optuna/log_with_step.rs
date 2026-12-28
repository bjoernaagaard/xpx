use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna/log-with-step",
    name: "log-with-step",
    pack: Pack::Optuna,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow combining `log=True` with `step=` on Optuna suggestions.",
};

const FLOAT_MESSAGE: &str = "suggest_float cannot combine log=True with step=, and Optuna raises ValueError(\"The parameter `step` is not supported when `log` is true.\"). Drop either step= or log=True.";
const INT_MESSAGE: &str = "suggest_int with log=True only allows step=1, and Optuna raises ValueError for any other step. Set step=1 or drop log=True.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let is_int = match attr.attr.as_str() {
        "suggest_float" => false,
        "suggest_int" => true,
        _ => return,
    };

    let Some(log_kw) = call.arguments.find_keyword("log") else {
        return;
    };
    if !matches!(log_kw.value, Expr::BooleanLiteral(ref lit) if lit.value) {
        return;
    }

    let Some(step_kw) = call.arguments.find_keyword("step") else {
        return;
    };
    if matches!(step_kw.value, Expr::NoneLiteral(_)) {
        return;
    }
    if is_int
        && matches!(
            step_kw.value,
            Expr::NumberLiteral(ref num)
                if matches!(num.value, Number::Int(ref int) if int.as_u64() == Some(1))
        )
    {
        return;
    }

    let message = if is_int { INT_MESSAGE } else { FLOAT_MESSAGE };
    if let Some(edit) =
        remove_keyword_argument(&call.arguments, step_kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
