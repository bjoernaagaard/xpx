use std::cell::Cell;

use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, ExprName};
use ruff_text_size::Ranged;

use super::{constructor, has_unpacking, keyword, member, methods};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::set_keyword;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/aci-without-infinite-bounds",
    name: "aci-without-infinite-bounds",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Allow infinite bounds during adaptive conformal inference.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    if has_unpacking(call)
        || keyword(call, "allow_infinite_bounds")
            .is_some_and(|v| v.as_boolean_literal_expr().is_some_and(|b| b.value))
    {
        return;
    }
    let Some(receiver) = attr.value.as_name_expr() else {
        return;
    };
    let saw_aci_ctor = Cell::new(false);
    let all_aci_or_self_update = checker.all_assignments_match(&attr.value, |rhs| {
        if is_aci_constructor(checker, rhs) {
            saw_aci_ctor.set(true);
            true
        } else {
            is_self_chained_update(rhs, receiver.id.as_str())
        }
    });
    if !all_aci_or_self_update
        || !saw_aci_ctor.get()
        || !has_adapt_call(checker, &attr.value, receiver)
    {
        return;
    }
    let fix = set_keyword(checker, &call.arguments, "allow_infinite_bounds", "True")
        .map(Fix::unsafe_edit);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Adaptive conformal inference can drive miscoverage to zero. Pass allow_infinite_bounds=True to prevent predict from raising ValueError.",
        fix,
    );
}

fn is_aci_constructor<'a>(checker: &Checker<'a>, rhs: &'a Expr) -> bool {
    constructor(rhs).is_some_and(|c| {
        member(checker, &c.func) == Some("TimeSeriesRegressor")
            && keyword(c, "method")
                .and_then(Expr::as_string_literal_expr)
                .is_some_and(|s| s.value.to_str() == "aci")
    })
}

fn is_self_chained_update(mut expr: &Expr, name: &str) -> bool {
    let mut saw_call = false;
    loop {
        let Some(call) = expr.as_call_expr() else {
            return saw_call && matches!(expr, Expr::Name(n) if n.id.as_str() == name);
        };
        let Expr::Attribute(attr) = &*call.func else {
            return false;
        };
        if !matches!(
            attr.attr.as_str(),
            "fit"
                | "conformalize"
                | "fit_conformalize"
                | "partial_fit"
                | "update"
                | "adapt_conformal_inference"
        ) {
            return false;
        }
        saw_call = true;
        expr = &attr.value;
    }
}

fn has_adapt_call(checker: &Checker<'_>, receiver_expr: &Expr, receiver: &ExprName) -> bool {
    if methods(checker, receiver_expr).any(|(name, _)| name == "adapt_conformal_inference") {
        return true;
    }
    let semantic = checker.semantic();
    let Some(resolved) = semantic.resolve_name(receiver) else {
        return false;
    };
    let owning_scope = semantic.binding(resolved).scope;
    semantic.scopes[owning_scope]
        .get_all(receiver.id.as_str())
        .flat_map(|bid| semantic.binding(bid).references())
        .any(|ref_id| {
            let reference = semantic.reference(ref_id);
            if reference.scope_id() != semantic.scope_id {
                return false;
            }
            let Some(expr_id) = reference.expression_id() else {
                return false;
            };
            let Some(parent) = semantic.parent_expression_id(expr_id) else {
                return false;
            };
            let Some(attr) = semantic
                .expression(parent)
                .and_then(Expr::as_attribute_expr)
            else {
                return false;
            };
            if attr.attr.as_str() != "adapt_conformal_inference" {
                return false;
            }
            let Some(grandparent) = semantic.parent_expression_id(parent) else {
                return false;
            };
            semantic
                .expression(grandparent)
                .and_then(Expr::as_call_expr)
                .and_then(|c| c.func.as_attribute_expr())
                .is_some_and(|func_attr| std::ptr::eq(func_attr, attr))
        })
}
