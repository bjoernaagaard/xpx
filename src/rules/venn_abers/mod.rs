pub mod cross_missing_n_splits;
pub mod inductive_missing_cal_size;
pub mod stratify_without_shuffle;
pub mod unseeded_calibration_split;
pub mod venn_abers_on_training_rows;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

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

pub(crate) fn imported_name<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    expr: &'a Expr,
) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "venn_abers") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["venn_abers", .., name] => Some(name),
        _ => None,
    }
}

pub(crate) fn positional_arg(args: &Arguments, index: usize) -> Option<&Expr> {
    if args.args.iter().take(index + 1).any(Expr::is_starred_expr) {
        return None;
    }
    args.args.get(index)
}

pub(crate) fn has_non_none_estimator(args: &Arguments) -> bool {
    args.find_keyword("estimator")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(args, 0))
        .is_some_and(|expr| !expr.is_none_literal_expr())
}

pub(crate) fn has_keyword_unpacking(args: &Arguments) -> bool {
    args.keywords.iter().any(|kw| kw.arg.is_none())
}

pub(crate) fn append_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    keyword: &str,
) -> Option<Edit> {
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let range = arguments.range();
    let last = checker
        .tokens()
        .in_range(TextRange::new(range.start(), range.end()))
        .iter()
        .rev()
        .filter(|token| !token.kind().is_trivia())
        .nth(1)?;
    let separator = match last.kind() {
        TokenKind::Lpar => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{separator}{keyword}"), last.end()))
}

pub(crate) fn set_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    match arguments.find_keyword(name) {
        Some(keyword) => Some(Edit::range_replacement(
            value.to_string(),
            keyword.value.range(),
        )),
        None => append_keyword(checker, arguments, &format!("{name}={value}")),
    }
}
