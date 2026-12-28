use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::venn_abers::{imported_name, positional_arg};

pub static RULE: RuleMeta = RuleMeta {
    id: "venn_abers/venn-abers-on-training-rows",
    name: "venn-abers-on-training-rows",
    pack: Pack::VennAbers,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Reject fitting or calibrating Venn-Abers on training-set probabilities.",
};

pub fn check_calc_p0p1<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let p_expr = call
        .arguments
        .find_keyword("p_cal")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 0));
    let Some(p_name) = p_expr.and_then(training_identifier_name) else {
        return;
    };
    report_p_cal(checker, call, p_name);
}

pub fn check_fit<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) || !is_venn_abers_receiver(checker, receiver) {
        return;
    }

    let p_expr = call
        .arguments
        .find_keyword("p_cal")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 0));
    let Some(p_name) = p_expr.and_then(training_identifier_name) else {
        return;
    };

    let message = format!(
        "Fitting Venn-Abers calibration on training-set probabilities ({p_name}) learns isotonic calibration from overconfident in-sample predictions and breaks finite-sample validity. Fit the base classifier on a proper training split and calibrate VennAbers on disjoint held-out calibration probabilities (p_cal, y_cal)."
    );
    checker.report(&RULE, call.range(), message);
}

pub fn check_predict<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(p_name) = call
        .arguments
        .find_keyword("p_cal")
        .and_then(|kw| training_identifier_name(&kw.value))
    else {
        return;
    };
    report_p_cal(checker, call, p_name);
}

fn report_p_cal(checker: &mut Checker<'_>, call: &ExprCall, p_name: &str) {
    let message = format!(
        "Passing training-set probabilities ({p_name}) as p_cal into Venn-Abers calibration leaks in-sample overconfidence into isotonic bounds and breaks calibration validity. Pass probabilities predicted on a disjoint calibration split instead."
    );
    checker.report(&RULE, call.range(), message);
}

fn is_venn_abers_receiver<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> bool {
    is_venn_abers_ctor(checker, receiver)
        || checker.all_assignments_match(receiver, |rhs| is_venn_abers_ctor(checker, rhs))
}

fn is_venn_abers_ctor(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    imported_name(checker, &call.func) == Some("VennAbers")
}

fn training_identifier_name(expr: &Expr) -> Option<&str> {
    let Expr::Name(name) = expr else {
        return None;
    };
    let ident = name.id.as_str();
    is_training_identifier(ident).then_some(ident)
}

fn is_training_identifier(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if ["cal", "val", "hold", "test", "oof"]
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
