use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::positional_arg;

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/importance-on-training-rows",
    name: "importance-on-training-rows",
    pack: Pack::Fippy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Warn when fippy feature importance is evaluated on training rows.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let x_expr = call
        .arguments
        .find_keyword("X")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 0));
    let Some(Expr::Name(name)) = x_expr else {
        return;
    };
    let x_name = name.id.as_str();
    if !is_training_identifier(x_name) {
        return;
    }

    let message = format!(
        "Computing fippy feature importance on training rows ({x_name}) measures in-sample training loss change rather than held-out predictive value. Evaluate importance on held-out validation or future delivery rows instead."
    );
    checker.report(&RULE, call.range(), message);
}

fn is_training_identifier(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if ["val", "hold", "test", "eval", "out"]
        .iter()
        .any(|excluded| lower.contains(excluded))
    {
        return false;
    }
    if lower.contains("training") {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|part| matches!(part, "train" | "trn" | "tr" | "fit"))
}
