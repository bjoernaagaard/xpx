use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{remove_keyword_argument, set_keyword_value};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::restriction_value;
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/marginalize-missing-n-samples",
    name: "marginalize-missing-n-samples",
    pack: Pack::Fippy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require n_samples= for restriction='marginalize' and forbid it for 'resample'.",
};

const MARGINALIZE_MESSAGE: &str = "fippy restriction='marginalize' requires n_samples= and raises ValueError when omitted or None. Pass n_samples= (for example n_samples=50).";
const RESAMPLE_MESSAGE: &str = "fippy restriction='resample' forbids n_samples= and raises ValueError when n_samples is provided. Remove n_samples= or switch to restriction='marginalize'.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(restriction) = restriction_value(call) else {
        return;
    };

    match restriction {
        "marginalize" => check_marginalize(checker, call),
        "resample" => check_resample(checker, call),
        _ => {}
    }
}

fn check_marginalize<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let n_samples = call.arguments.find_keyword("n_samples");
    let missing_or_none = match n_samples {
        Some(kw) => matches!(kw.value, Expr::NoneLiteral(_)),
        None => !has_keyword_unpacking(&call.arguments),
    };
    if !missing_or_none {
        return;
    }

    if let Some(edit) = set_keyword_value(checker, &call.arguments, "n_samples", "100") {
        checker.report_with_fix(
            &RULE,
            call.range(),
            MARGINALIZE_MESSAGE,
            Fix::unsafe_edit(edit),
        );
    } else {
        checker.report(&RULE, call.range(), MARGINALIZE_MESSAGE);
    }
}

fn check_resample<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(kw) = call.arguments.find_keyword("n_samples") else {
        return;
    };
    if matches!(kw.value, Expr::NoneLiteral(_)) {
        return;
    }

    if let Some(edit) =
        remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(
            &RULE,
            call.range(),
            RESAMPLE_MESSAGE,
            Fix::unsafe_edit(edit),
        );
    } else {
        checker.report(&RULE, call.range(), RESAMPLE_MESSAGE);
    }
}
