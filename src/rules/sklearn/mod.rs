mod array_split_rolling_origin;
mod auc_from_labels;
mod column_transformer_removed;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &array_split_rolling_origin::RULE,
    &auc_from_labels::RULE,
    &column_transformer_removed::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&column_transformer_removed::RULE) {
        column_transformer_removed::check(checker, call);
    }

    if checker.is_rule_enabled(&auc_from_labels::RULE) {
        auc_from_labels::check(checker, call);
    }

    if checker.is_rule_enabled(&array_split_rolling_origin::RULE)
        && matches!(&*call.func, Expr::Attribute(a) if a.attr.as_str() == "array_split")
    {
        array_split_rolling_origin::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn member<'a, 'src: 'a>(checker: &Checker<'src>, expr: &'a Expr, module: &str) -> Option<&'a str> {
    let name = checker.semantic().resolve_qualified_name(expr)?;
    let ["sklearn", submodule, symbol] = name.segments() else {
        return None;
    };
    (*submodule == module && checker.resolves_unambiguously_to_module(expr, "sklearn"))
        .then_some(*symbol)
}

fn following<'a>(checker: &Checker<'a>) -> &'a [Stmt] {
    use ruff_python_ast::traversal::{self, EnclosingSuite};
    let stmt = checker.semantic().current_statement();
    let suite = match checker.semantic().current_statement_parent() {
        Some(parent) => traversal::suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    suite.map_or(&[], |s| s.next_siblings())
}
