use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::{Ranged, TextSize};

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::append_argument_edit;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/bagging-without-frequency",
    name: "bagging-without-frequency",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Flag inactive row subsampling at zero bagging frequency.",
};

const ESTIMATOR: &str = "LightGBM leaves row bagging off at frequency zero. Set a positive subsample_freq to use the row fraction, or remove the fraction to train on all rows.";
const NATIVE: &str = "LightGBM leaves row bagging off at frequency zero. Set a positive bagging_freq to use the row fraction, or remove the fraction to train on all rows.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, member: &str) {
    let (edit, message) = if matches!(member, "cv" | "train") {
        let Some(params) = super::params(call) else {
            return;
        };
        let items = params.items.iter().map(|item| {
            item.key
                .as_ref()?
                .as_string_literal_expr()
                .map(|key| (key.value.to_str(), &item.value))
        });
        let Some(edit) = bagging_edit(items, || {
            Some(Edit::insertion(
                r#""bagging_freq": 1, "#.into(),
                params.start() + TextSize::new(1),
            ))
        }) else {
            return;
        };
        (edit, NATIVE)
    } else if super::LGBM_ESTIMATORS.contains(&member) && call.arguments.args.is_empty() {
        let items = call
            .arguments
            .keywords
            .iter()
            .map(|kw| kw.arg.as_ref().map(|key| (key.as_str(), &kw.value)));
        let Some(edit) = bagging_edit(items, || {
            append_argument_edit(checker, &call.arguments, "subsample_freq=1")
        }) else {
            return;
        };
        (edit, ESTIMATOR)
    } else {
        return;
    };
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        Some(Fix::unsafe_edit(edit)),
        Evidence::note(
            call.arguments.range(),
            "Bagging fraction is below one with no positive frequency",
        ),
    );
}

fn enable_frequency(value: &Expr) -> Edit {
    Edit::range_replacement("1".into(), value.range())
}

// The same aliases are accepted in native parameter dictionaries and estimator keywords.
// An absent frequency uses LightGBM's default of zero.
fn bagging_edit<'a>(
    items: impl Iterator<Item = Option<(&'a str, &'a Expr)>>,
    insert: impl FnOnce() -> Option<Edit>,
) -> Option<Edit> {
    let mut fraction = false;
    let mut frequency = None;
    for item in items {
        let (key, value) = item?;
        match key {
            "bagging_fraction" | "sub_row" | "subsample" | "bagging" => {
                if fraction
                    || !matches!(value.as_number_literal_expr()?.value, Number::Float(f) if f > 0.0 && f < 1.0)
                {
                    return None;
                }
                fraction = true;
            }
            "bagging_freq" | "subsample_freq" => {
                if frequency.replace(value).is_some()
                    || !matches!(&value.as_number_literal_expr()?.value, Number::Int(i) if i.as_u64() == Some(0))
                {
                    return None;
                }
            }
            "boosting" | "boost" | "boosting_type"
                if !matches!(
                    value.as_string_literal_expr()?.value.to_str(),
                    "gbdt" | "gbrt"
                ) =>
            {
                return None;
            }
            "data_sample_strategy"
                if value.as_string_literal_expr()?.value.to_str() != "bagging" =>
            {
                return None;
            }
            "pos_bagging_fraction"
            | "pos_sub_row"
            | "pos_subsample"
            | "pos_bagging"
            | "neg_bagging_fraction"
            | "neg_sub_row"
            | "neg_subsample"
            | "neg_bagging"
            | "bagging_by_query" => return None,
            _ => {}
        }
    }
    if !fraction {
        return None;
    }
    frequency.map_or_else(insert, |value| Some(enable_frequency(value)))
}
