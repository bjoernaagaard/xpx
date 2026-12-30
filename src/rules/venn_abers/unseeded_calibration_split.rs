use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::set_keyword_value;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use crate::rules::venn_abers::has_non_none_estimator;

pub static RULE: RuleMeta = RuleMeta {
    id: "venn_abers/unseeded-calibration-split",
    name: "unseeded-calibration-split",
    pack: Pack::VennAbers,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `random_state` when shuffling Venn-Abers calibration splits.",
};

const CALIBRATOR_MESSAGE: &str = "Shuffled Venn-Abers calibration without an integer random_state makes the proper-training/calibration split or cross-calibration folds non-reproducible. Pass random_state=0 (or another fixed integer seed) or set shuffle=False for chronological splits.";
const CV_MC_MESSAGE: &str = "Shuffled VennAbersCV or VennAbersMultiClass without an integer random_state makes calibration splits non-reproducible. Pass an integer random_state.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, class_name: &str) {
    if !checker.is_rule_enabled(&RULE) || has_keyword_unpacking(&call.arguments) {
        return;
    }

    if call
        .arguments
        .find_keyword("random_state")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
    {
        return;
    }

    let message = match class_name {
        "VennAbersCalibrator" | "VennAbersRegressor" => {
            if !has_non_none_estimator(&call.arguments)
                || call.arguments.find_keyword("cv").is_some()
                || call
                    .arguments
                    .find_keyword("shuffle")
                    .is_some_and(|kw| matches!(&kw.value, Expr::BooleanLiteral(b) if !b.value))
            {
                return;
            }
            CALIBRATOR_MESSAGE
        }
        "VennAbersMultiClass" | "VennAbersCV" => {
            let is_shuffled = call
                .arguments
                .find_keyword("shuffle")
                .is_some_and(|kw| matches!(&kw.value, Expr::BooleanLiteral(b) if b.value));
            if !is_shuffled {
                return;
            }
            CV_MC_MESSAGE
        }
        _ => return,
    };

    if let Some(edit) = set_keyword_value(checker, &call.arguments, "random_state", "0") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
