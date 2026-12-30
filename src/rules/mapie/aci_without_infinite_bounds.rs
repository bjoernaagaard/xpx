use std::cell::RefCell;

use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprName, Stmt};
use ruff_python_semantic::analyze::typing::find_binding_value;
use ruff_python_semantic::{BindingId, BindingKind, NodeId, ScopeId, ScopeKind, SemanticModel};
use ruff_text_size::{Ranged, TextSize};

use super::{constructor, is_fluent_update_method, member};
use crate::checker::Checker;
use crate::edits::set_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, keyword_value};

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
    if has_keyword_unpacking(&call.arguments)
        || keyword_value(call, "allow_infinite_bounds")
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
    let Some((chain, owning_scope, chained_adapt_in_scope)) =
        resolve_receiver_chain(checker, receiver, &aci_ctors)
    else {
        return;
    };
    let Some(adapted_in_scope) =
        inspect_chain_references(checker, &chain, owning_scope, call.start())
    else {
        return;
    };
    if !(chained_adapt_in_scope || adapted_in_scope) {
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

/// Inspect all references to `chain` in the call's scope and (when nested) the receiver's owning
/// scope in one pass. Returns `None` if a prior same-scope or any owning-scope `.set_params(...)`
/// or non-`"aci"` `.method` store/del can invalidate ACI; otherwise returns whether
/// `adapt_conformal_inference` was called on `chain` in the call's scope.
fn inspect_chain_references(
    checker: &Checker<'_>,
    chain: &[BindingId],
    owning_scope: ScopeId,
    call_start: TextSize,
) -> Option<bool> {
    let semantic = checker.semantic();
    let mut adapted = false;
    for ref_id in chain
        .iter()
        .flat_map(|&id| semantic.binding(id).references())
    {
        let reference = semantic.reference(ref_id);
        let ref_scope = reference.scope_id();
        let in_call_scope = ref_scope == semantic.scope_id;
        if !in_call_scope && ref_scope != owning_scope {
            continue;
        }
        let Some(expr_id) = reference.expression_id() else {
            continue;
        };
        if walk_reference_chain(semantic, expr_id, in_call_scope, call_start)? {
            adapted = true;
        }
    }
    Some(adapted)
}

fn walk_reference_chain(
    semantic: &SemanticModel<'_>,
    mut expr_id: NodeId,
    in_call_scope: bool,
    call_start: TextSize,
) -> Option<bool> {
    let mut adapted = false;
    while let Some(parent) = semantic.parent_expression_id(expr_id) {
        let Some(attr) = semantic
            .expression(parent)
            .and_then(Expr::as_attribute_expr)
        else {
            break;
        };
        let name = attr.attr.as_str();
        if name == "method"
            && !attr.ctx.is_load()
            && !is_literal_aci_store(semantic, parent, attr)
            && (!in_call_scope || attr.start() < call_start)
        {
            return None;
        }
        let Some(grandparent) = semantic.parent_expression_id(parent) else {
            break;
        };
        let Some(method_call) = semantic
            .expression(grandparent)
            .and_then(Expr::as_call_expr)
        else {
            break;
        };
        if !method_call
            .func
            .as_attribute_expr()
            .is_some_and(|func_attr| std::ptr::eq(func_attr, attr))
        {
            break;
        }
        if name == "set_params"
            && changes_method_from_aci(method_call)
            && (!in_call_scope || method_call.start() < call_start)
        {
            return None;
        }
        if in_call_scope && name == "adapt_conformal_inference" {
            adapted = true;
        }
        if !is_fluent_update_method(name) && name != "set_params" {
            break;
        }
        expr_id = grandparent;
    }
    Some(adapted)
}

fn is_literal_aci_store(
    semantic: &SemanticModel<'_>,
    attr_node_id: NodeId,
    attr: &ExprAttribute,
) -> bool {
    if !attr.ctx.is_store() {
        return false;
    }
    let Some(stmt) = semantic.statements(attr_node_id).next() else {
        return false;
    };
    let is_aci_str = |expr: &Expr| {
        expr.as_string_literal_expr()
            .is_some_and(|s| s.value.to_str() == "aci")
    };
    match stmt {
        Stmt::Assign(assign) => {
            assign.targets.iter().any(|t| t.range() == attr.range()) && is_aci_str(&assign.value)
        }
        Stmt::AnnAssign(ann) => {
            ann.target.range() == attr.range() && ann.value.as_deref().is_some_and(is_aci_str)
        }
        _ => false,
    }
}

/// Partition the owning scope's verified ACI constructor and self-update assignments to
/// `receiver` in source order into linear chains. Every ACI constructor starts a fresh chain,
/// and subsequent fluent self-updates (`model = model.fit(...)`) attach to it so adaptation
/// evidence stays isolated to the matching constructor chain.
fn resolve_receiver_chain(
    checker: &Checker<'_>,
    receiver: &ExprName,
    aci_ctors: &[TextSize],
) -> Option<(Vec<BindingId>, ScopeId, bool)> {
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
                return Some((chain, owning_scope, chain_has_adapt));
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

    in_matched.then_some((chain, owning_scope, chain_has_adapt))
}

fn is_aci_constructor<'a>(checker: &Checker<'a>, rhs: &'a Expr) -> bool {
    !chains_method_changing_set_params(rhs)
        && constructor(rhs).is_some_and(|c| {
            member(checker, &c.func) == Some("TimeSeriesRegressor")
                && keyword_value(c, "method")
                    .and_then(Expr::as_string_literal_expr)
                    .is_some_and(|s| s.value.to_str() == "aci")
        })
}

fn changes_method_from_aci(call: &ExprCall) -> bool {
    has_keyword_unpacking(&call.arguments)
        || !call.arguments.args.is_empty()
        || keyword_value(call, "method").is_some_and(|v| {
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
