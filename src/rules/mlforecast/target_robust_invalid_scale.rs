use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "mlforecast/target-robust-invalid-scale",
    name: "target-robust-invalid-scale",
    pack: Pack::Mlforecast,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "mlforecast LocalRobustScaler accepts only \"iqr\" or \"mad\" for scale.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(scale_expr) = call.arguments.find_argument_value("scale", 0) else {
        return;
    };
    let Expr::StringLiteral(scale) = scale_expr else {
        return;
    };
    if matches!(scale.value.to_str(), "iqr" | "mad") {
        return;
    }

    let message = "mlforecast LocalRobustScaler accepts only \"iqr\" or \"mad\" for scale. Any other string silently falls back to \"mad\". Pass scale=\"iqr\" or scale=\"mad\".";
    let fix = (!checker
        .indexer()
        .comment_ranges()
        .intersects(scale_expr.range()))
    .then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            "\"iqr\"".to_string(),
            scale_expr.range(),
        ))
    });
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        Evidence::note(
            scale_expr.range(),
            "Scale is a string other than iqr or mad",
        ),
    );
}
