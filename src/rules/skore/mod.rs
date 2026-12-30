pub mod comparison_report_too_few;
pub mod confusion_matrix_data_source_both;
pub mod deprecated_data_analyze;
pub mod evaluate_invalid_string_splitter;
pub mod metrics_frame_verbose_flat_index;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &comparison_report_too_few::RULE,
    &confusion_matrix_data_source_both::RULE,
    &deprecated_data_analyze::RULE,
    &evaluate_invalid_string_splitter::RULE,
    &metrics_frame_verbose_flat_index::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(name) = imported_name(checker, &call.func) {
        match name {
            "ComparisonReport" | "compare" => comparison_report_too_few::check(checker, call),
            "evaluate" => evaluate_invalid_string_splitter::check(checker, call),
            _ => {}
        }
        return;
    }

    if let Expr::Attribute(attr) = call.func.as_ref() {
        match attr.attr.as_str() {
            "confusion_matrix" => confusion_matrix_data_source_both::check(checker, call),
            "analyze" => deprecated_data_analyze::check(checker, call, attr),
            "frame" => metrics_frame_verbose_flat_index::check(checker, call),
            _ => {}
        }
    }
}

fn imported_name<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "skore") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["skore", .., name] => Some(name),
        _ => None,
    }
}
