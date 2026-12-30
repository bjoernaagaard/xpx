use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::restriction_value;
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/refit-incompatible-args",
    name: "refit-incompatible-args",
    pack: Pack::Fippy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require learner= and forbid distribution=/n_samples= with restriction='refit'.",
};

const MESSAGE: &str = "fippy restriction='refit' requires learner= and forbids distribution= and n_samples=, raising ValueError otherwise. Pass learner= without distribution= or n_samples=, or call explainer.loco().";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if restriction_value(call) != Some("refit") {
        return;
    }

    let dist_kw = call
        .arguments
        .find_keyword("distribution")
        .filter(|kw| !matches!(kw.value, Expr::NoneLiteral(_)));
    let n_samples_kw = call
        .arguments
        .find_keyword("n_samples")
        .filter(|kw| !matches!(kw.value, Expr::NoneLiteral(_)));
    let missing_learner = match call.arguments.find_keyword("learner") {
        Some(kw) => matches!(kw.value, Expr::NoneLiteral(_)),
        None => !has_keyword_unpacking(&call.arguments),
    };

    if dist_kw.is_none() && n_samples_kw.is_none() && !missing_learner {
        return;
    }

    let mut edits: Vec<Edit> = [dist_kw, n_samples_kw]
        .into_iter()
        .flatten()
        .filter_map(|kw| {
            remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
        })
        .collect();
    edits.sort_by_key(Edit::start);
    let mut non_overlapping: Vec<Edit> = Vec::with_capacity(edits.len());
    for edit in edits {
        if non_overlapping
            .last()
            .is_none_or(|prev| prev.end() <= edit.start())
        {
            non_overlapping.push(edit);
        }
    }

    let mut iter = non_overlapping.into_iter();
    if let Some(first) = iter.next() {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edits(first, iter));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
