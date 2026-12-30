use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_ignored_test_path, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/unseeded-sampling",
    name: "unseeded-sampling",
    pack: Pack::Pymc,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require a non-negative `random_seed=` on PyMC sampling calls.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(kw) = call.arguments.find_keyword("random_seed") {
        if is_neg_one(&kw.value) {
            let fix = Fix::unsafe_edit(Edit::range_replacement(
                "random_seed=0".to_string(),
                kw.range(),
            ));
            checker.report_full(
                &RULE,
                Severity::Error,
                kw.range(),
                "random_seed=-1 raises ValueError in PyMC 6. Pass a non-negative integer seed (for example random_seed=0) or a numpy.random.Generator.",
                Some(fix),
            );
        } else if kw.value.is_none_literal_expr() && !is_ignored_test_path(checker.path()) {
            let fix = Fix::unsafe_edit(Edit::range_replacement(
                "random_seed=0".to_string(),
                kw.range(),
            ));
            checker.report_full(
                &RULE,
                Severity::Warning,
                kw.range(),
                "random_seed=None draws unseeded samples in PyMC and changes posterior or predictive draws across runs. Pass random_seed=0 (or a seeded numpy.random.Generator).",
                Some(fix),
            );
        }
        return;
    }

    if is_ignored_test_path(checker.path()) || !lists_every_argument(&call.arguments) {
        return;
    }

    let func = checker.slice(call.func.as_ref());
    let message = format!(
        "{func} without a fixed random_seed= draws different posterior or predictive samples on every run. Pass random_seed=0 (or a seeded numpy.random.Generator)."
    );
    let fix = append_keyword_without_comments(checker, &call.arguments, "random_seed=0")
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, Severity::Warning, call.range(), message, fix);
}

fn is_neg_one(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::UnaryOp(unary)
            if unary.op == UnaryOp::USub
                && matches!(
                    unary.operand.as_ref(),
                    Expr::NumberLiteral(num)
                        if matches!(&num.value, Number::Int(int) if int.as_u8() == Some(1))
                )
    )
}
