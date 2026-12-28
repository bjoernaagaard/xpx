use std::cell::RefCell;

use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, ExprName};
use ruff_python_semantic::analyze::typing::find_binding_value;
use ruff_python_semantic::{BindingId, BindingKind, ScopeKind};
use ruff_text_size::{Ranged, TextSize};

use super::{
    constructor, has_unpacking, is_fluent_update_method, keyword, member, methods_on_bindings,
};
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
    let name = receiver.id.as_str();
    let aci_ctors: RefCell<Vec<TextSize>> = RefCell::new(Vec::new());
    if !checker.all_assignments_match(&attr.value, |rhs| {
        if is_aci_constructor(checker, rhs) {
            aci_ctors.borrow_mut().push(rhs.start());
            true
        } else {
            is_self_chained_update(rhs, name)
        }
    }) {
        return;
    }
    let mut aci_ctors = aci_ctors.into_inner();
    if aci_ctors.is_empty() {
        return;
    }
    aci_ctors.sort_unstable();
    let Some((chain, chained_adapt_in_scope)) =
        resolve_receiver_chain(checker, receiver, &aci_ctors)
    else {
        return;
    };
    if has_prior_method_store(checker, &chain, call.start()) {
        return;
    }
    let mut adapted = chained_adapt_in_scope;
    for (method, method_call) in methods_on_bindings(checker, chain.into_iter()) {
        if method == "set_params"
            && changes_method_from_aci(method_call)
            && method_call.start() < call.start()
        {
            return;
        }
        if method == "adapt_conformal_inference" {
            adapted = true;
        }
    }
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

fn resolve_receiver_binding(checker: &Checker<'_>, receiver: &ExprName) -> Option<BindingId> {
    let semantic = checker.semantic();
    let resolved = semantic.resolve_name(receiver);
    if let Some(id) = resolved
        && semantic.binding(id).scope == semantic.scope_id
    {
        return Some(id);
    }
    if matches!(semantic.current_scope().kind, ScopeKind::Function(_))
        && let Some(local_id) = semantic.current_scope().get(receiver.id.as_str())
    {
        return Some(local_id);
    }
    resolved
}

fn has_prior_method_store(
    checker: &Checker<'_>,
    chain: &[BindingId],
    call_start: TextSize,
) -> bool {
    let semantic = checker.semantic();
    chain
        .iter()
        .flat_map(|&id| semantic.binding(id).references())
        .any(|ref_id| {
            let reference = semantic.reference(ref_id);
            if reference.scope_id() != semantic.scope_id {
                return false;
            }
            let Some(mut expr_id) = reference.expression_id() else {
                return false;
            };
            while let Some(parent) = semantic.parent_expression_id(expr_id) {
                let Some(attr) = semantic
                    .expression(parent)
                    .and_then(Expr::as_attribute_expr)
                else {
                    break;
                };
                if attr.attr.as_str() == "method"
                    && !attr.ctx.is_load()
                    && attr.start() < call_start
                {
                    return true;
                }
                let Some(grandparent) = semantic.parent_expression_id(parent) else {
                    break;
                };
                let Some(call) = semantic
                    .expression(grandparent)
                    .and_then(Expr::as_call_expr)
                else {
                    break;
                };
                if !call
                    .func
                    .as_attribute_expr()
                    .is_some_and(|func_attr| std::ptr::eq(func_attr, attr))
                    || (!is_fluent_update_method(attr.attr.as_str())
                        && attr.attr.as_str() != "set_params")
                {
                    break;
                }
                expr_id = grandparent;
            }
            false
        })
}

/// Partition the owning scope's verified ACI constructor and self-update assignments to
/// `receiver` in source order into linear chains. Every ACI constructor starts a fresh chain,
/// and subsequent fluent self-updates (`model = model.fit(...)`) attach to it so adaptation
/// evidence stays isolated to the matching constructor chain.
fn resolve_receiver_chain(
    checker: &Checker<'_>,
    receiver: &ExprName,
    aci_ctors: &[TextSize],
) -> Option<(Vec<BindingId>, bool)> {
    let resolved = resolve_receiver_binding(checker, receiver)?;
    let semantic = checker.semantic();
    let owning_scope = semantic.binding(resolved).scope;
    let same_scope = owning_scope == semantic.scope_id;
    let name = receiver.id.as_str();

    let mut bindings: Vec<BindingId> = semantic.scopes[owning_scope].get_all(name).collect();
    bindings.sort_unstable_by_key(|&id| semantic.binding(id).start());

    let mut chain: Vec<BindingId> = Vec::new();
    let mut has_ctor = false;
    let mut chain_has_adapt = false;
    let mut in_matched = false;

    for bid in bindings {
        let binding = semantic.binding(bid);
        if !matches!(binding.kind, BindingKind::Assignment) {
            continue;
        }
        let rhs = find_binding_value(binding, semantic)?;
        if aci_ctors.binary_search(&rhs.start()).is_ok() {
            if in_matched {
                return Some((chain, chain_has_adapt));
            }
            chain.clear();
            has_ctor = true;
            chain_has_adapt = same_scope && chains_method(rhs, "adapt_conformal_inference");
            chain.push(bid);
        } else if has_ctor {
            if same_scope && chains_method(rhs, "adapt_conformal_inference") {
                chain_has_adapt = true;
            }
            chain.push(bid);
        }
        if bid == resolved {
            if !has_ctor {
                return None;
            }
            in_matched = true;
        }
    }

    in_matched.then_some((chain, chain_has_adapt))
}

fn is_aci_constructor<'a>(checker: &Checker<'a>, rhs: &'a Expr) -> bool {
    !chains_method_changing_set_params(rhs)
        && constructor(rhs).is_some_and(|c| {
            member(checker, &c.func) == Some("TimeSeriesRegressor")
                && keyword(c, "method")
                    .and_then(Expr::as_string_literal_expr)
                    .is_some_and(|s| s.value.to_str() == "aci")
        })
}

fn changes_method_from_aci(call: &ExprCall) -> bool {
    has_unpacking(call)
        || !call.arguments.args.is_empty()
        || keyword(call, "method").is_some_and(|v| {
            v.as_string_literal_expr()
                .is_none_or(|s| s.value.to_str() != "aci")
        })
}

fn chains_method_changing_set_params(mut expr: &Expr) -> bool {
    while let Some(call) = expr.as_call_expr() {
        let Expr::Attribute(attr) = &*call.func else {
            break;
        };
        if attr.attr.as_str() == "set_params" && changes_method_from_aci(call) {
            return true;
        }
        expr = &attr.value;
    }
    false
}

fn chains_method(mut expr: &Expr, target: &str) -> bool {
    while let Some(call) = expr.as_call_expr() {
        let Expr::Attribute(attr) = &*call.func else {
            break;
        };
        if attr.attr.as_str() == target {
            return true;
        }
        expr = &attr.value;
    }
    false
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
        let method = attr.attr.as_str();
        let allowed = is_fluent_update_method(method)
            || (method == "set_params" && !changes_method_from_aci(call));
        if !allowed {
            return false;
        }
        saw_call = true;
        expr = &attr.value;
    }
}
