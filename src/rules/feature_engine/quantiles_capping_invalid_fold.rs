use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::feature_engine::is_string_literal;

pub static RULE: RuleMeta = RuleMeta {
    id: "feature_engine/quantiles-capping-invalid-fold",
    name: "quantiles-capping-invalid-fold",
    pack: Pack::FeatureEngine,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `fold=` in `(0, 0.20]` or `'auto'` when `capping_method='quantiles'`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(method_kw) = call.arguments.find_keyword("capping_method") else {
        return;
    };
    if !is_string_literal(&method_kw.value, "quantiles") {
        return;
    }

    let Some(fold_kw) = call.arguments.find_keyword("fold") else {
        return;
    };
    if !is_invalid_quantile_fold(&fold_kw.value) {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"auto\"".to_string(),
        fold_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "With capping_method='quantiles', Feature-engine requires fold in (0, 0.20] or 'auto' and raises ValueError otherwise. Pass a tail quantile such as fold=0.05 or fold='auto'.",
        fix,
    );
}

fn is_invalid_quantile_fold(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(_) => true,
            Number::Float(val) => !(*val > 0.0 && *val <= 0.20),
            Number::Complex { .. } => false,
        },
        Expr::UnaryOp(unary) => match unary.op {
            UnaryOp::USub => matches!(
                unary.operand.as_ref(),
                Expr::NumberLiteral(num) if matches!(num.value, Number::Int(_) | Number::Float(_))
            ),
            UnaryOp::UAdd => is_invalid_quantile_fold(&unary.operand),
            _ => false,
        },
        _ => false,
    }
}
