use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "glum/scale-predictors-without-intercept",
    name: "scale-predictors-without-intercept",
    pack: Pack::Glum,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow `scale_predictors=True` with `fit_intercept=False` in `glum` regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(scale_kw) = call.arguments.find_keyword("scale_predictors") else {
        return;
    };
    if !matches!(&scale_kw.value, Expr::BooleanLiteral(lit) if lit.value) {
        return;
    }

    let Some(intercept_kw) = call.arguments.find_keyword("fit_intercept") else {
        return;
    };
    if !matches!(&intercept_kw.value, Expr::BooleanLiteral(lit) if !lit.value) {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "True".to_string(),
        intercept_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "scale_predictors=True is not supported when fit_intercept=False and raises ValueError in glum. Set fit_intercept=True or scale_predictors=False.",
        fix,
    );
}
