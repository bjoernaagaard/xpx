use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/lightgbm-tuner-deprecated-feature-args",
    name: "lightgbm-tuner-deprecated-feature-args",
    pack: Pack::OptunaIntegration,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Flag deprecated feature_name= and categorical_feature= arguments on LightGBMTuner(CV).",
};

const MESSAGE: &str = "Passing feature_name= or categorical_feature= to LightGBMTuner or LightGBMTunerCV is deprecated because LightGBM 4.6+ removed those arguments from train() and cv(). Pass them to lightgbm.Dataset() instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let feature_kw = call
        .arguments
        .find_keyword("feature_name")
        .filter(|kw| !matches!(kw.value, Expr::NoneLiteral(_)));
    let cat_kw = call
        .arguments
        .find_keyword("categorical_feature")
        .filter(|kw| !matches!(kw.value, Expr::NoneLiteral(_)));

    if feature_kw.is_none() && cat_kw.is_none() {
        return;
    }

    let mut edits: Vec<Edit> = [feature_kw, cat_kw]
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
