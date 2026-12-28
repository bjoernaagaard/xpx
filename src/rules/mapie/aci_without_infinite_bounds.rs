use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, ExprName, Stmt};
use ruff_python_semantic::{BindingId, BindingKind, ScopeKind};
use ruff_text_size::Ranged;

use super::{constructor, has_unpacking, keyword, member, methods_on_bindings};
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
    if !checker.all_assignments_match(&attr.value, |rhs| {
        is_aci_constructor(checker, rhs) || is_self_chained_update(rhs, name)
    }) {
        return;
    }
    let Some((chain, chained_adapt_in_scope)) = resolve_receiver_chain(checker, receiver) else {
        return;
    };
    let adapted = chained_adapt_in_scope
        || methods_on_bindings(checker, chain.into_iter())
            .any(|(method, _)| method == "adapt_conformal_inference");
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
    if let Some(id) = semantic.resolve_name(receiver)
        && semantic.binding(id).scope == semantic.scope_id
    {
        return Some(id);
    }
    if matches!(semantic.current_scope().kind, ScopeKind::Function(_))
        && let Some(local_id) = semantic.current_scope().get(receiver.id.as_str())
    {
        return Some(local_id);
    }
    semantic.resolve_name(receiver)
}

/// Partition the owning scope's validated assignments to `receiver` into per-constructor chains
/// (`ctor` followed by zero or more self-chained updates) and return the chain containing
/// `receiver`'s resolved binding plus whether that chain invokes `.adapt_conformal_inference(...)`
/// directly in the current scope.
fn resolve_receiver_chain(
    checker: &Checker<'_>,
    receiver: &ExprName,
) -> Option<(Vec<BindingId>, bool)> {
    let resolved = resolve_receiver_binding(checker, receiver)?;
    let semantic = checker.semantic();
    let owning_scope = semantic.binding(resolved).scope;
    let same_scope = owning_scope == semantic.scope_id;
    let name = receiver.id.as_str();

    let mut bindings: Vec<BindingId> = semantic.scopes[owning_scope].get_all(name).collect();
    bindings.sort_unstable_by_key(|&id| semantic.binding(id).start());

    let mut chain: Vec<BindingId> = Vec::new();
    let mut chain_has_adapt = false;
    let mut in_matched = false;

    for bid in bindings {
        let binding = semantic.binding(bid);
        if !matches!(binding.kind, BindingKind::Assignment) {
            continue;
        }
        let rhs = assignment_rhs(binding.statement(semantic)?, name)?;
        if is_self_chained_update(rhs, name) {
            if chain.is_empty() {
                return None;
            }
            if same_scope && chains_method(rhs, "adapt_conformal_inference") {
                chain_has_adapt = true;
            }
            chain.push(bid);
        } else {
            if in_matched {
                return Some((chain, chain_has_adapt));
            }
            chain.clear();
            chain_has_adapt = same_scope && chains_method(rhs, "adapt_conformal_inference");
            chain.push(bid);
        }
        if bid == resolved {
            in_matched = true;
        }
    }

    in_matched.then_some((chain, chain_has_adapt))
}

fn assignment_rhs<'a>(stmt: &'a Stmt, name: &str) -> Option<&'a Expr> {
    match stmt {
        Stmt::Assign(assign)
            if assign.targets.len() == 1
                && matches!(assign.targets[0], Expr::Name(ref t) if t.id.as_str() == name) =>
        {
            Some(&assign.value)
        }
        Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(t) if t.id.as_str() == name) => {
            ann.value.as_deref()
        }
        _ => None,
    }
}

fn is_aci_constructor<'a>(checker: &Checker<'a>, rhs: &'a Expr) -> bool {
    !chains_method(rhs, "set_params")
        && constructor(rhs).is_some_and(|c| {
            member(checker, &c.func) == Some("TimeSeriesRegressor")
                && keyword(c, "method")
                    .and_then(Expr::as_string_literal_expr)
                    .is_some_and(|s| s.value.to_str() == "aci")
        })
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
