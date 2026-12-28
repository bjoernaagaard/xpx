pub mod importance_on_training_rows;
pub mod marginalize_missing_n_samples;
pub mod refit_incompatible_args;
pub mod scalar_loss_function;
pub mod shapley_parallel_n_jobs;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &importance_on_training_rows::RULE,
    &marginalize_missing_n_samples::RULE,
    &refit_incompatible_args::RULE,
    &scalar_loss_function::RULE,
    &shapley_parallel_n_jobs::RULE,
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
    if is_fippy_explainer_call(checker, call) {
        scalar_loss_function::check(checker, call);
        return;
    }

    if let Expr::Attribute(attr) = call.func.as_ref() {
        match attr.attr.as_str() {
            "shapley" => {
                importance_on_training_rows::check(checker, call);
                marginalize_missing_n_samples::check(checker, call);
                refit_incompatible_args::check(checker, call);
                shapley_parallel_n_jobs::check(checker, call);
            }
            "loo" => {
                importance_on_training_rows::check(checker, call);
                marginalize_missing_n_samples::check(checker, call);
                refit_incompatible_args::check(checker, call);
            }
            "loco" | "pfi" | "cfi" | "rfi" | "sage" => {
                importance_on_training_rows::check(checker, call);
            }
            _ => {}
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn is_fippy_explainer_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "fippy") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|qname| matches!(qname.segments(), ["fippy", .., "Explainer"]))
}

/// Returns the positional argument at `index` unless an earlier starred argument shifts positions.
pub(crate) fn positional_arg(args: &Arguments, index: usize) -> Option<&Expr> {
    if args.args.iter().take(index + 1).any(Expr::is_starred_expr) {
        return None;
    }
    args.args.get(index)
}

pub(crate) fn has_keyword_unpacking(args: &Arguments) -> bool {
    args.keywords.iter().any(|kw| kw.arg.is_none())
}

pub(crate) fn restriction_value(call: &ExprCall) -> Option<&str> {
    let expr = call
        .arguments
        .find_keyword("restriction")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 2))?;
    match expr {
        Expr::StringLiteral(s) => Some(s.value.to_str()),
        _ => None,
    }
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
        _ if arguments.is_empty() => "",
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
