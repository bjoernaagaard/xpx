pub mod cross_missing_n_splits;
pub mod inductive_missing_cal_size;
pub mod stratify_without_shuffle;
pub mod unseeded_calibration_split;
pub mod venn_abers_on_training_rows;

use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &cross_missing_n_splits::RULE,
    &inductive_missing_cal_size::RULE,
    &stratify_without_shuffle::RULE,
    &unseeded_calibration_split::RULE,
    &venn_abers_on_training_rows::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(name) = imported_name(checker, &call.func) {
        match name {
            "VennAbersCalibrator" | "VennAbersMultiClass" => {
                cross_missing_n_splits::check(checker, call);
                inductive_missing_cal_size::check(checker, call);
                stratify_without_shuffle::check(checker, call, name);
                unseeded_calibration_split::check(checker, call, name);
            }
            "VennAbersRegressor" => {
                cross_missing_n_splits::check(checker, call);
                inductive_missing_cal_size::check(checker, call);
                unseeded_calibration_split::check(checker, call, name);
            }
            "VennAbersCV" => {
                cross_missing_n_splits::check(checker, call);
                stratify_without_shuffle::check(checker, call, name);
                unseeded_calibration_split::check(checker, call, name);
            }
            "calc_p0p1" => {
                venn_abers_on_training_rows::check_calc_p0p1(checker, call);
            }
            _ => {}
        }
        return;
    }

    if let Expr::Attribute(attr) = call.func.as_ref() {
        match attr.attr.as_str() {
            "fit" => venn_abers_on_training_rows::check_fit(checker, call, &attr.value),
            "predict_proba" | "predict" => {
                venn_abers_on_training_rows::check_predict(checker, call);
            }
            _ => {}
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn imported_name<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "venn_abers") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["venn_abers", .., name] => Some(name),
        _ => None,
    }
}

fn has_non_none_estimator(args: &Arguments) -> bool {
    args.find_argument_value("estimator", 0)
        .is_some_and(|expr| !expr.is_none_literal_expr())
}
