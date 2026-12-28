use std::cell::Cell;

use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{constructor, has_unpacking, keyword, member, methods, scope_methods};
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
    let ctor_count = Cell::new(0usize);
    let saw_chained_adapt = Cell::new(false);
    let all_aci_or_self_update = checker.all_assignments_match(&attr.value, |rhs| {
        if is_aci_constructor(checker, rhs) {
            ctor_count.set(ctor_count.get() + 1);
            if chains_adapt_call(rhs) {
                saw_chained_adapt.set(true);
            }
            true
        } else {
            is_self_chained_update(rhs, receiver.id.as_str(), &saw_chained_adapt)
        }
    });
    let ctors = ctor_count.get();
    if !all_aci_or_self_update || ctors == 0 {
        return;
    }
    let adapted = if ctors == 1 {
        saw_chained_adapt.get()
            || scope_methods(checker, receiver).any(|(name, _)| name == "adapt_conformal_inference")
    } else {
        methods(checker, &attr.value).any(|(name, _)| name == "adapt_conformal_inference")
    };
    if !adapted {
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

fn chains_adapt_call(mut expr: &Expr) -> bool {
    while let Some(call) = expr.as_call_expr() {
        let Expr::Attribute(attr) = &*call.func else {
            break;
        };
        if attr.attr.as_str() == "adapt_conformal_inference" {
            return true;
        }
        expr = &attr.value;
    }
    false
}

fn is_self_chained_update(mut expr: &Expr, name: &str, saw_chained_adapt: &Cell<bool>) -> bool {
    let mut saw_call = false;
    let mut chained_adapt = false;
    loop {
        let Some(call) = expr.as_call_expr() else {
            let ok = saw_call && matches!(expr, Expr::Name(n) if n.id.as_str() == name);
            if ok && chained_adapt {
                saw_chained_adapt.set(true);
            }
            return ok;
        };
        let Expr::Attribute(attr) = &*call.func else {
            return false;
        };
        let method = attr.attr.as_str();
        if !matches!(
            method,
            "fit"
                | "conformalize"
                | "fit_conformalize"
                | "partial_fit"
                | "update"
                | "adapt_conformal_inference"
        ) {
            return false;
        }
        if method == "adapt_conformal_inference" {
            chained_adapt = true;
        }
        saw_call = true;
        expr = &attr.value;
    }
}
