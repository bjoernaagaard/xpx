use std::cell::RefCell;

use ruff_diagnostics::Fix;
use ruff_python_ast::traversal::suite;
use ruff_python_ast::{Expr, ExprCall, ExprName, Stmt};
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
    let aci_ctors: RefCell<Vec<TextSize>> = RefCell::new(Vec::new());
    if !checker.all_assignments_match(&attr.value, |rhs| {
        if is_aci_constructor(checker, rhs) {
            aci_ctors.borrow_mut().push(rhs.start());
        }
        true
    }) {
        return;
    }
    let aci_ctors = aci_ctors.into_inner();
    if aci_ctors.is_empty() {
        return;
    }
    let Some((chain, ctor_start, chained_adapt_in_scope)) =
        resolve_receiver_chain(checker, receiver, call.start(), &aci_ctors)
    else {
        return;
    };
    let mut adapted = chained_adapt_in_scope;
    for (method, method_call) in methods_on_bindings(checker, chain.into_iter()) {
        if is_in_sibling_arm_of_call(checker, method_call.start(), call.start()) {
            if method == "adapt_conformal_inference"
                && is_loop_carried_sibling_arm(checker, method_call.start(), ctor_start)
            {
                adapted = true;
            }
            continue;
        }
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

/// Partition the owning scope's simple assignments to `receiver` in source order into reaching
/// constructor/self-update chains. Assignments inside a mutually exclusive `if`/`match` arm
/// relative to `call_start` do not alter chain state (though their `BindingId` is retained on an
/// active chain so source-order references in `call`'s own arm are still inspected). A dominating
/// ACI constructor starts a fresh chain, whereas conditional ACI constructors merge with earlier
/// reaching ACI chains so joined `if`/`else` branches are order-independent. When any prior or
/// loop-shared non-ACI assignment exists, the matched constructor must dominate `call_start`.
fn resolve_receiver_chain(
    checker: &Checker<'_>,
    receiver: &ExprName,
    call_start: TextSize,
    aci_ctors: &[TextSize],
) -> Option<(Vec<BindingId>, TextSize, bool)> {
    let resolved = resolve_receiver_binding(checker, receiver)?;
    let semantic = checker.semantic();
    let owning_scope = semantic.binding(resolved).scope;
    let same_scope = owning_scope == semantic.scope_id;
    let name = receiver.id.as_str();

    let mut bindings: Vec<BindingId> = semantic.scopes[owning_scope].get_all(name).collect();
    bindings.sort_unstable_by_key(|&id| semantic.binding(id).start());

    let mut chain: Vec<BindingId> = Vec::new();
    let mut chain_ctor: Option<BindingId> = None;
    let mut chain_has_adapt = false;
    let mut matched: Option<(Vec<BindingId>, BindingId, bool)> = None;
    let mut in_matched = false;
    let mut saw_non_aci = false;

    for bid in bindings {
        let binding = semantic.binding(bid);
        if !matches!(binding.kind, BindingKind::Assignment) {
            continue;
        }
        let stmt = binding.statement(semantic)?;
        if is_in_sibling_arm_of_call(checker, stmt.start(), call_start) {
            if chain_ctor.is_some() {
                chain.push(bid);
            }
            if bid == resolved {
                chain_ctor?;
                in_matched = true;
            }
            continue;
        }
        let rhs = find_binding_value(binding, semantic)?;
        if aci_ctors.contains(&rhs.start()) {
            let has_adapt = same_scope && chains_method(rhs, "adapt_conformal_inference");
            if in_matched && let Some(ctor) = chain_ctor {
                matched = Some((std::mem::take(&mut chain), ctor, chain_has_adapt));
                in_matched = false;
                chain_ctor = Some(bid);
                chain_has_adapt = has_adapt;
            } else if chain_ctor.is_none() || stmt_dominates_call(checker, stmt, call_start) {
                chain.clear();
                chain_ctor = Some(bid);
                chain_has_adapt = has_adapt;
            } else {
                chain_has_adapt |= has_adapt;
            }
            chain.push(bid);
        } else if chain_ctor.is_some() && is_self_chained_update(rhs, name) {
            if same_scope && chains_method(rhs, "adapt_conformal_inference") {
                chain_has_adapt = true;
            }
            chain.push(bid);
        } else {
            if stmt.start() < call_start || shares_enclosing_loop(checker, stmt.start()) {
                saw_non_aci = true;
            }
            if in_matched && let Some(ctor) = chain_ctor {
                matched = Some((std::mem::take(&mut chain), ctor, chain_has_adapt));
                in_matched = false;
            } else {
                chain.clear();
            }
            chain_ctor = None;
            chain_has_adapt = false;
        }
        if bid == resolved {
            chain_ctor?;
            in_matched = true;
        }
    }

    if in_matched && let Some(ctor) = chain_ctor {
        matched = Some((chain, ctor, chain_has_adapt));
    }
    let (chain, ctor_bid, chain_has_adapt) = matched?;
    let ctor_stmt = semantic.binding(ctor_bid).statement(semantic)?;
    if saw_non_aci && (!same_scope || !stmt_dominates_call(checker, ctor_stmt, call_start)) {
        return None;
    }
    Some((chain, ctor_stmt.start(), chain_has_adapt))
}

fn shares_enclosing_loop(checker: &Checker<'_>, offset: TextSize) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(|s| matches!(s, Stmt::For(_) | Stmt::While(_)) && s.range().contains(offset))
}

fn is_loop_carried_sibling_arm(
    checker: &Checker<'_>,
    offset: TextSize,
    ctor_start: TextSize,
) -> bool {
    checker.semantic().current_statements().any(|s| {
        matches!(s, Stmt::For(_) | Stmt::While(_))
            && s.range().contains(offset)
            && !s.range().contains(ctor_start)
    })
}

fn is_in_sibling_arm_of_call(
    checker: &Checker<'_>,
    offset: TextSize,
    call_start: TextSize,
) -> bool {
    let semantic = checker.semantic();
    let current = semantic.current_statement();
    if current.range().contains(offset)
        && is_in_earlier_arm_before_test(current, offset, call_start)
    {
        return true;
    }
    let mut prev = current;
    for ancestor in semantic.current_statements().skip(1) {
        if ancestor.range().contains(offset)
            && let Some(current_block) = suite(prev, ancestor)
            && is_in_other_arm_body(ancestor, &current_block, offset)
        {
            return true;
        }
        prev = ancestor;
    }
    false
}

/// When `call_start` sits in an `elif` test or `match` case guard, any earlier arm body of that
/// same statement cannot have executed.
fn is_in_earlier_arm_before_test(stmt: &Stmt, offset: TextSize, call_start: TextSize) -> bool {
    let contains = |body: &[Stmt], pos: TextSize| body.iter().any(|s| s.range().contains(pos));
    let precedes = |body: &[Stmt]| body.last().is_some_and(|s| s.end() <= call_start);
    match stmt {
        Stmt::If(if_stmt) => {
            let mut arms = std::iter::once(if_stmt.body.as_slice())
                .chain(if_stmt.elif_else_clauses.iter().map(|c| c.body.as_slice()));
            if arms.clone().any(|arm| contains(arm, call_start)) {
                return false;
            }
            arms.any(|arm| precedes(arm) && contains(arm, offset))
        }
        Stmt::Match(match_stmt) => {
            if match_stmt
                .cases
                .iter()
                .any(|c| contains(&c.body, call_start))
            {
                return false;
            }
            match_stmt
                .cases
                .iter()
                .any(|c| precedes(&c.body) && contains(&c.body, offset))
        }
        _ => false,
    }
}

fn is_in_other_arm_body(ancestor: &Stmt, current_block: &[Stmt], offset: TextSize) -> bool {
    let current_start = current_block.first().map(Ranged::start);
    let contains = |body: &[Stmt]| body.iter().any(|s| s.range().contains(offset));
    match ancestor {
        Stmt::If(if_stmt) => std::iter::once(if_stmt.body.as_slice())
            .chain(if_stmt.elif_else_clauses.iter().map(|c| c.body.as_slice()))
            .any(|arm| arm.first().map(Ranged::start) != current_start && contains(arm)),
        Stmt::Match(match_stmt) => match_stmt.cases.iter().any(|case| {
            case.body.first().map(Ranged::start) != current_start && contains(&case.body)
        }),
        _ => false,
    }
}

fn stmt_dominates_call(checker: &Checker<'_>, ctor_stmt: &Stmt, call_start: TextSize) -> bool {
    if ctor_stmt.start() >= call_start {
        return false;
    }
    let semantic = checker.semantic();
    let mut prev = semantic.current_statement();
    for ancestor in semantic.current_statements().skip(1) {
        if let Some(block) = suite(prev, ancestor)
            && block.iter().any(|s| s.range() == ctor_stmt.range())
        {
            return true;
        }
        prev = ancestor;
    }
    checker
        .module_body()
        .iter()
        .any(|s| s.range() == ctor_stmt.range())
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
