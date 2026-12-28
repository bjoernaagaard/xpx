use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::optuna_integration::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/lightgbm-tuner-missing-valid-sets",
    name: "lightgbm-tuner-missing-valid-sets",
    pack: Pack::OptunaIntegration,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require non-None valid_sets= on LightGBMTuner calls.",
};

const MESSAGE: &str = "LightGBMTuner requires valid_sets= and raises ValueError(\"`valid_sets` is required.\") when valid_sets is omitted or None. Pass valid_sets= or use LightGBMTunerCV.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let missing_or_none = match call.arguments.find_keyword("valid_sets") {
        Some(kw) => matches!(kw.value, Expr::NoneLiteral(_)),
        None => {
            !has_keyword_unpacking(&call.arguments)
                && !call.arguments.args.iter().any(Expr::is_starred_expr)
                && call.arguments.args.len() < 4
        }
    };

    if missing_or_none {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
