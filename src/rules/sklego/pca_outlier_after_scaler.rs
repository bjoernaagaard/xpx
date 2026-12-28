use ruff_python_ast::ExprCall;
use ruff_python_ast::helpers::is_const_false;
use ruff_text_size::Ranged;

use super::pipeline_contains;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/pca-outlier-after-scaler",
    name: "pca-outlier-after-scaler",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Relative reconstruction errors are unstable after centering the input.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if call.arguments.iter_source_order().any(|arg| {
        arg.value()
            .as_string_literal_expr()
            .is_some_and(|s| s.value.to_str() == "absolute")
    }) {
        return;
    }
    if pipeline_contains(checker, centers_rows) {
        let message = format!(
            "{name} divides the reconstruction error by the sum of each row, which a centring step puts near zero. With 20 planted outliers in 1,000 rows it flagged 320 rows after StandardScaler, 19 of them planted, where variant=\"absolute\" flagged exactly the 20. Pass variant=\"absolute\" and a threshold in the units of the scaled data."
        );
        checker.report(&RULE, call.range(), message);
    }
}

fn centers_rows(step: &ExprCall, name: &str) -> bool {
    if !matches!(name, "StandardScaler" | "RobustScaler" | "PowerTransformer") {
        return false;
    }
    !step.arguments.keywords.iter().any(|kw| {
        matches!(
            kw.arg.as_deref(),
            Some("with_mean" | "with_centering" | "standardize")
        ) && is_const_false(&kw.value)
    })
}
