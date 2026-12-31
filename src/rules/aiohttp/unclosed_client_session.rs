use ruff_python_ast::helpers::any_over_stmt;
use ruff_python_ast::{Expr, ExprCall, ExprName, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::{is_aiohttp_connector, is_client_session};
use crate::checker::Checker;
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, in_raises_context, keyword_value, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "aiohttp/unclosed-client-session",
    name: "unclosed-client-session",
    pack: Pack::Aiohttp,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Close a local aiohttp client session after its last request.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    let discarded = match sem.current_expression_parent() {
        Some(Expr::Attribute(_)) => is_request(sem.current_expression_grandparent(), call.range()),
        None => sem.current_statement().is_expr_stmt(),
        Some(_) => false,
    };
    if discarded && is_session_in_function(checker, call) {
        report(checker, call);
        return true;
    }
    false
}

pub fn is_unclosed_assignment(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    if sem.current_expression_parent().is_some() {
        return false;
    }
    let target = match sem.current_statement() {
        Stmt::Assign(assign)
            if let [target] = assign.targets.as_slice()
                && assign.value.range() == call.range() =>
        {
            target
        }
        Stmt::AnnAssign(assign)
            if assign
                .value
                .as_ref()
                .is_some_and(|v| v.range() == call.range()) =>
        {
            assign.target.as_ref()
        }
        _ => return false,
    };
    is_session_in_function(checker, call) && only_used_for_requests(checker, target, call)
}

pub fn check_assignment(checker: &mut Checker<'_>, stmt: &Stmt) {
    let (target, value) = match stmt {
        Stmt::Assign(assign) if let [target] = assign.targets.as_slice() => {
            (target, Some(assign.value.as_ref()))
        }
        Stmt::AnnAssign(assign) => (assign.target.as_ref(), assign.value.as_deref()),
        _ => return,
    };
    if let Some(Expr::Call(call)) = value
        && is_session_in_function(checker, call)
        && only_used_for_requests(checker, target, call)
    {
        report(checker, call);
    }
}

fn is_session_in_function(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    sem.current_scope().kind.is_function()
        && !sem.in_annotation()
        && !sem.in_type_alias_value()
        && !sem.in_deferred_type_alias_value()
        && is_client_session(checker, &call.func)
        && !may_borrow_connector(checker, call)
        && !in_raises_context(checker)
}

/// A connector created elsewhere can have its own owner, and closing the session would close it.
fn may_borrow_connector(checker: &Checker<'_>, call: &ExprCall) -> bool {
    has_keyword_unpacking(&call.arguments)
        || keyword_value(call, "connector").is_some_and(|value| {
            !value.is_none_literal_expr()
                && !value
                    .as_call_expr()
                    .is_some_and(|ctor| is_aiohttp_connector(checker, &ctor.func))
        })
}

fn report(checker: &mut Checker<'_>, call: &ExprCall) {
    checker.report(
        &RULE,
        call.range(),
        "This client session has no owner to close it. In async code, use `async with` on the session around the requests and response handling.",
    );
}

fn only_used_for_requests(checker: &Checker<'_>, target: &Expr, call: &ExprCall) -> bool {
    let Expr::Name(name) = target else {
        return false;
    };
    let sem = checker.semantic();
    let scope = sem.current_scope();
    let Some(id) = scope.get(&name.id) else {
        return false;
    };
    // Only the final assignment can reach the reference scan, even for repeated rebindings.
    if sem.binding(id).range() != target.range()
        || has_class_scope_name_collision(sem, &name.id)
        || !checker.all_assignments_match(target, |value| value.range() == call.range())
    {
        return false;
    }
    scope
        .get_all(&name.id)
        .flat_map(|id| sem.binding(id).references())
        .all(|id| {
            let reference = sem.reference(id);
            reference.scope_id() == sem.scope_id
                && reference
                    .expression_id()
                    .is_some_and(|node| is_request(sem.expressions(node).nth(2), reference.range()))
        })
        && !(checker.in_loop() && may_read_previous_iteration(checker, name))
}

// A read on the next iteration can precede the assignment in source order. The
// forward binding pass can leave that read unresolved or attach it to an outer name.
fn may_read_previous_iteration(checker: &Checker<'_>, target: &ExprName) -> bool {
    // Bound the lookback even for generated loops with many distinct sessions.
    const MAX_PREFIX_TOKENS: usize = 2048;

    let Some(outer) = checker
        .semantic()
        .current_statements()
        .take_while(|stmt| !stmt.is_function_def_stmt())
        .filter(|stmt| matches!(stmt, Stmt::For(_) | Stmt::While(_)))
        .last()
    else {
        return false;
    };
    let prefix = TextRange::new(outer.start(), target.start());
    if checker.tokens().in_range(prefix).len() > MAX_PREFIX_TOKENS {
        return true;
    }
    let mut read = false;
    any_over_stmt(outer, |expr| {
        let Expr::Name(name) = expr else {
            return false;
        };
        read = name.ctx.is_load() && name.id == target.id && prefix.contains(name.start());
        read || name.range() == target.range()
    });
    read
}

// A response context manages the request result, not the session that made it.
fn is_request(grandparent: Option<&Expr>, receiver: TextRange) -> bool {
    grandparent.and_then(method_call).is_some_and(|(attr, _)| {
        attr.value.range() == receiver
            && matches!(
                attr.attr.as_str(),
                "request"
                    | "get"
                    | "head"
                    | "options"
                    | "post"
                    | "put"
                    | "patch"
                    | "delete"
                    | "ws_connect"
            )
    })
}
