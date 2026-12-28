mod aci_without_infinite_bounds;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&aci_without_infinite_bounds::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if call
        .func
        .as_attribute_expr()
        .is_some_and(|a| a.attr.as_str() == "predict")
        && checker.is_rule_enabled(&aci_without_infinite_bounds::RULE)
    {
        aci_without_infinite_bounds::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "mapie") {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        ["mapie", .., name] => Some(*name),
        _ => None,
    }
}

fn constructor(mut expr: &Expr) -> Option<&ExprCall> {
    loop {
        let call = expr.as_call_expr()?;
        if let Expr::Attribute(attr) = &*call.func
            && attr.value.is_call_expr()
        {
            expr = &attr.value;
        } else {
            return Some(call);
        }
    }
}

fn keyword<'a>(call: &'a ExprCall, name: &str) -> Option<&'a Expr> {
    Some(&call.arguments.find_keyword(name)?.value)
}

fn has_unpacking(call: &ExprCall) -> bool {
    call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

fn methods<'a>(
    checker: &Checker<'a>,
    receiver: &Expr,
) -> impl Iterator<Item = (&'a str, &'a ExprCall)> {
    let semantic = checker.semantic();
    receiver
        .as_name_expr()
        .and_then(|name| semantic.resolve_name(name))
        .into_iter()
        .flat_map(|id| semantic.binding(id).references())
        .filter_map(move |id| {
            let reference = semantic.reference(id);
            if reference.scope_id() != semantic.scope_id {
                return None;
            }
            let parent = semantic.parent_expression_id(reference.expression_id()?)?;
            let attr = semantic.expression(parent)?.as_attribute_expr()?;
            let call = semantic
                .expression(semantic.parent_expression_id(parent)?)?
                .as_call_expr()?;
            std::ptr::eq(call.func.as_attribute_expr()?, attr).then_some((attr.attr.as_str(), call))
        })
}
