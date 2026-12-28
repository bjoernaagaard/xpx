use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "quantile_forest/monotonic-cst-multi-samples-leaf",
    name: "monotonic-cst-multi-samples-leaf",
    pack: Pack::QuantileForest,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `max_samples_leaf=1` when `monotonic_cst` is set on quantile forest regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(mono_kw) = call.arguments.find_keyword("monotonic_cst") else {
        return;
    };
    if mono_kw.value.is_none_literal_expr() {
        return;
    }

    let Some(msl_kw) = call.arguments.find_keyword("max_samples_leaf") else {
        return;
    };
    if is_int_one(&msl_kw.value) {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "1".to_string(),
        msl_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "Monotonicity constraints require max_samples_leaf=1 in quantile-forest and raise ValueError when max_samples_leaf is None or > 1. Set max_samples_leaf=1 or drop monotonic_cst.",
        fix,
    );
}

fn is_int_one(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::NumberLiteral(num) if matches!(&num.value, Number::Int(int) if int.as_u64() == Some(1))
    )
}
