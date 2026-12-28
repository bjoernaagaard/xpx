mod beeswarm_ax_with_plot_size;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Keyword, ModModule, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&beeswarm_ax_with_plot_size::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(member) = shap_member(checker, &call.func) else {
        return;
    };
    if member == "beeswarm" && checker.is_rule_enabled(&beeswarm_ax_with_plot_size::RULE) {
        beeswarm_ax_with_plot_size::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// The final name of the `shap` symbol that `expr` refers to, such as `TreeExplainer`.
fn shap_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "shap") {
        return None;
    }
    let name = checker.semantic().resolve_qualified_name(expr)?;
    match name.segments() {
        ["shap", .., member] => Some(member),
        _ => None,
    }
}

/// Replace the value of `keyword`, unless that drops a comment.
fn replace_keyword_value(checker: &Checker<'_>, keyword: &Keyword, value: &str) -> Option<Fix> {
    let range = keyword.value.range();
    (!checker.indexer().comment_ranges().intersects(range))
        .then(|| Fix::unsafe_edit(Edit::range_replacement(value.to_owned(), range)))
}
