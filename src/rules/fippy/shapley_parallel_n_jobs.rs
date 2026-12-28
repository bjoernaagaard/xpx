use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/shapley-parallel-n-jobs",
    name: "shapley-parallel-n-jobs",
    pack: Pack::Fippy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject n_jobs != 1 on fippy Explainer.shapley() calls.",
};

const MESSAGE: &str =
    "fippy Explainer.shapley() raises ValueError when n_jobs != 1. Omit n_jobs or pass n_jobs=1.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword("n_jobs") else {
        return;
    };
    if matches!(
        kw.value,
        Expr::NumberLiteral(ref num) if matches!(&num.value, Number::Int(i) if i.as_i64() == Some(1))
    ) {
        return;
    }

    if let Some(edit) =
        remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
