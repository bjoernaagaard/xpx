mod cols_left_to_dtype;
mod deprecated_in_category_encoders;
mod encode_before_split;
mod encoder_noise_without_seed;
mod hashing_default_components;
mod invalid_handle_option;
mod named_cols_after_array_step;
mod nan_into_pipeline;
mod ordinal_mapping_pairs;
mod ordinal_mapping_unknown;
mod removed_in_category_encoders;
mod sklearn_ships_encoder;
mod supervised_encoder_without_target;
mod transform_with_test_target;
mod wrapper_fit_returns_none;
mod zero_regularization;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt, token::TokenKind,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &cols_left_to_dtype::RULE,
    &deprecated_in_category_encoders::RULE,
    &encode_before_split::RULE,
    &encoder_noise_without_seed::RULE,
    &hashing_default_components::RULE,
    &invalid_handle_option::RULE,
    &named_cols_after_array_step::RULE,
    &nan_into_pipeline::RULE,
    &ordinal_mapping_pairs::RULE,
    &ordinal_mapping_unknown::RULE,
    &removed_in_category_encoders::RULE,
    &sklearn_ships_encoder::RULE,
    &supervised_encoder_without_target::RULE,
    &transform_with_test_target::RULE,
    &wrapper_fit_returns_none::RULE,
    &zero_regularization::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[(
    "category_encoders/deprecated-in-category-encoders",
    FixSafety::Unsafe,
    "get_feature_names_out requires 2.6+, and max_sample controlled HashingEncoder batching before 2.6.4.",
)];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if checker.is_rule_enabled(&removed_in_category_encoders::RULE) {
        removed_in_category_encoders::check(checker, expr);
    }
    if let Expr::Dict(dict) = expr
        && checker.is_rule_enabled(&ordinal_mapping_pairs::RULE)
    {
        ordinal_mapping_pairs::check(checker, dict);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let fname = function_name(&call.func);
    if fname == Some("fit_transform") && checker.is_rule_enabled(&encode_before_split::RULE) {
        encode_before_split::check(checker, call);
    }
    if matches!(fname, Some("fit" | "fit_transform"))
        && checker.is_rule_enabled(&supervised_encoder_without_target::RULE)
    {
        supervised_encoder_without_target::check(checker, call);
    }
    if fname == Some("transform") && checker.is_rule_enabled(&transform_with_test_target::RULE) {
        transform_with_test_target::check(checker, call);
    }
    if fname == Some("fit") && checker.is_rule_enabled(&wrapper_fit_returns_none::RULE) {
        wrapper_fit_returns_none::check(checker, call);
    }
    if checker.is_rule_enabled(&deprecated_in_category_encoders::RULE) {
        deprecated_in_category_encoders::check(checker, call);
    }
    let Some(name) = category_member(checker, &call.func) else {
        return;
    };
    if checker.is_rule_enabled(&encoder_noise_without_seed::RULE) {
        encoder_noise_without_seed::check(checker, call, name);
    }
    if name == "HashingEncoder" && checker.is_rule_enabled(&hashing_default_components::RULE) {
        hashing_default_components::check(checker, call);
    }
    if checker.is_rule_enabled(&invalid_handle_option::RULE) {
        invalid_handle_option::check(checker, call, name);
    }
    if name.ends_with("Encoder") && checker.is_rule_enabled(&named_cols_after_array_step::RULE) {
        named_cols_after_array_step::check(checker, call, name);
    }
    if name.ends_with("Encoder") && checker.is_rule_enabled(&nan_into_pipeline::RULE) {
        nan_into_pipeline::check(checker, call, name);
    }
    if name == "OrdinalEncoder" && checker.is_rule_enabled(&ordinal_mapping_unknown::RULE) {
        ordinal_mapping_unknown::check(checker, call);
    }
    if checker.is_rule_enabled(&sklearn_ships_encoder::RULE) {
        sklearn_ships_encoder::check(checker, call, name);
    }
    if checker.is_rule_enabled(&cols_left_to_dtype::RULE) {
        cols_left_to_dtype::check(checker, call, name);
    }
    if matches!(name, "WOEEncoder" | "CountTargetEncoder")
        && checker.is_rule_enabled(&zero_regularization::RULE)
    {
        zero_regularization::check(checker, call, name);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn is_supervised_encoder(name: &str) -> bool {
    matches!(
        name,
        "CatBoostEncoder"
            | "CountTargetEncoder"
            | "GLMMEncoder"
            | "JamesSteinEncoder"
            | "LeaveOneOutEncoder"
            | "MEstimateEncoder"
            | "QuantileEncoder"
            | "SummaryEncoder"
            | "WOEEncoder"
    )
}

fn category_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "category_encoders") {
        return None;
    }
    checker
        .semantic()
        .resolve_qualified_name(expr)?
        .segments()
        .last()
        .copied()
}

fn function_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

fn has_unpacking(args: &Arguments) -> bool {
    args.args.iter().any(Expr::is_starred_expr) || args.keywords.iter().any(|kw| kw.arg.is_none())
}

fn has_trivia(checker: &Checker<'_>, args: &Arguments) -> bool {
    checker.indexer().comment_ranges().intersects(args.range())
        || checker
            .indexer()
            .continuation_line_starts()
            .iter()
            .any(|&start| {
                start < args.end()
                    && checker.locator().line_index(start)
                        >= checker.locator().line_index(args.start())
            })
}

fn append_keyword(checker: &Checker<'_>, args: &Arguments, keyword: &str) -> Option<Fix> {
    if args.args.iter().any(Expr::is_generator_expr) {
        return None;
    }
    // Insert before a trailing comma, retaining parentheses around the last value.
    let mut tokens = checker
        .tokens()
        .in_range(args.range())
        .iter()
        .rev()
        .skip(1)
        .filter(|t| !t.kind().is_trivia());
    let last = tokens.find(|t| t.kind() != TokenKind::Comma)?;
    let prefix = if args.is_empty() { "" } else { ", " };
    Some(Fix::unsafe_edit(Edit::insertion(
        format!("{prefix}{keyword}"),
        last.end(),
    )))
}

fn handles_errors(checker: &Checker<'_>) -> bool {
    checker.semantic().current_statements().any(|stmt| match stmt {
        Stmt::Try(block) => !block.handlers.is_empty(),
        Stmt::With(block) => block.items.iter().any(|item| {
            let Expr::Call(call) = &item.context_expr else {return false};
            match function_name(&call.func) {
                Some("assertRaises"|"assertRaisesRegex") => true,
                Some("raises") => matches!(&*call.func,Expr::Attribute(attr) if matches!(&*attr.value,Expr::Name(n) if n.id=="pytest")),
                _ => false,
            }
        }),
        _ => false,
    })
}

fn sklearn_name<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<&'a str> {
    if checker.resolves_unambiguously_to_module(&call.func, "sklearn") {
        checker
            .semantic()
            .resolve_qualified_name(&call.func)?
            .segments()
            .last()
            .copied()
    } else {
        function_name(&call.func)
    }
}

fn inside_column_transformer(checker: &Checker<'_>) -> bool {
    let mut parents = checker.semantic().current_expressions().skip(1);
    matches!(parents.next(),Some(Expr::Tuple(_))) && parents.any(|expr| {
        matches!(expr,Expr::Call(outer) if matches!(sklearn_name(checker,outer),Some("ColumnTransformer"|"make_column_transformer")))
    })
}
