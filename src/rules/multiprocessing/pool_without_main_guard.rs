use std::cell::{Cell, OnceCell, RefCell};

use ruff_python_ast::{CmpOp, ExceptHandler, Expr, ExprCall, ExprName, Stmt, StmtIf, UnaryOp};
use ruff_python_semantic::{
    BindingId, BindingKind, Imported, NodeId, Scope, ScopeId, SemanticModel, SemanticModelFlags,
};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_name, is_unshadowed_builtin, lists_every_argument};

use super::{multiprocessing_member, unambiguous_head};

pub static RULE: RuleMeta = RuleMeta {
    id: "multiprocessing/pool-without-main-guard",
    name: "pool-without-main-guard",
    pack: Pack::Multiprocessing,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Guard process pool creation at module scope.",
};

const MESSAGE: &str = "Importing this module can start workers again under spawn or forkserver. Guard pool creation and use under `if __name__ == \"__main__\":`, leaving worker definitions importable at module scope.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextKind {
    SpawnOrForkserver,
    Default,
}

/// Per-module O(N) cache for `multiprocessing/pool-without-main-guard`.
///
/// Populated lazily on the first candidate module-scope pool call so files
/// without unguarded pool creation pay zero overhead, and repeated `mp.Pool()`
/// calls never rescan `sem.bindings` or `binding.references()`.
pub(crate) struct ModuleCache {
    earliest_main_guard_exit: Option<TextSize>,
    earliest_non_spawn_start_method: OnceCell<Option<TextSize>>,
    member_overrides: RefCell<FxHashMap<(BindingId, &'static str), Option<TextSize>>>,
}

impl ModuleCache {
    fn build(checker: &Checker<'_>) -> Self {
        Self {
            earliest_main_guard_exit: compute_earliest_main_guard_exit(checker),
            earliest_non_spawn_start_method: OnceCell::new(),
            member_overrides: RefCell::new(FxHashMap::default()),
        }
    }

    fn has_prior_main_guard_exit(&self, call_start: TextSize) -> bool {
        self.earliest_main_guard_exit
            .is_some_and(|exit_end| call_start >= exit_end)
    }

    fn has_prior_non_spawn_start_method(
        &self,
        checker: &Checker<'_>,
        call_start: TextSize,
    ) -> bool {
        (*self
            .earliest_non_spawn_start_method
            .get_or_init(|| compute_earliest_non_spawn_start_method(checker)))
        .is_some_and(|pos| pos < call_start)
    }

    fn has_prior_member_override(
        &self,
        checker: &Checker<'_>,
        receiver: &ExprName,
        member: &'static str,
        call_start: TextSize,
    ) -> bool {
        let sem = checker.semantic();
        let Some(id) = sem.only_binding(receiver) else {
            return true;
        };
        let key = (id, member);
        let earliest = if let Some(&cached) = self.member_overrides.borrow().get(&key) {
            cached
        } else {
            let computed = compute_earliest_member_override(sem, id, member);
            self.member_overrides.borrow_mut().insert(key, computed);
            computed
        };
        earliest.is_some_and(|pos| pos < call_start)
    }

    fn has_prior_pool_override(
        &self,
        checker: &Checker<'_>,
        receiver: &ExprName,
        call_start: TextSize,
    ) -> bool {
        self.has_prior_member_override(checker, receiver, "Pool", call_start)
    }
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    match call.func.as_ref() {
        Expr::Name(_) => {}
        Expr::Attribute(attr) if attr.attr.as_str() == "Pool" => {}
        _ => return,
    }
    let sem = checker.semantic();
    if !sem.current_scope().kind.is_module()
        || sem
            .flags
            .intersects(SemanticModelFlags::ANNOTATION | SemanticModelFlags::DEFERRED_TYPE_ALIAS)
        || sem.current_scopes().any(Scope::uses_star_imports)
        || !is_unshadowed_builtin(checker, "__name__")
        || !is_unguarded_module_call(checker, call)
    {
        return;
    }

    let cache = checker
        .multiprocessing_cache
        .get_or_init(|| ModuleCache::build(checker));
    if cache.has_prior_main_guard_exit(call.start()) {
        return;
    }

    let Some(context_kind) = pool_context_kind(checker, &call.func) else {
        return;
    };
    if let Expr::Attribute(attr) = call.func.as_ref()
        && let Expr::Name(receiver) = attr.value.as_ref()
        && cache.has_prior_pool_override(checker, receiver, call.start())
    {
        return;
    }
    if context_kind == ContextKind::Default
        && cache.has_prior_non_spawn_start_method(checker, call.start())
    {
        return;
    }

    checker.report(&RULE, call.range(), MESSAGE);
}

fn is_unguarded_module_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    let range = call.range();
    if !sem
        .current_expressions()
        .skip(1)
        .all(|parent| is_eager_in_parent_expr(parent, range))
    {
        return false;
    }
    let stmt = sem.current_statement();
    if !is_eager_in_current_stmt(stmt, range) {
        return false;
    }
    for parent in sem.current_statements().skip(1) {
        match parent {
            Stmt::If(branch) => {
                if !is_unguarded_if_arm(branch, stmt) {
                    return false;
                }
            }
            Stmt::Try(try_stmt) => {
                if !suite_contains_stmt(&try_stmt.body, stmt)
                    && !suite_contains_stmt(&try_stmt.finalbody, stmt)
                {
                    return false;
                }
            }
            Stmt::With(_) => {}
            _ => return false,
        }
    }
    true
}

fn is_eager_in_parent_expr(parent: &Expr, call_range: TextRange) -> bool {
    match parent {
        // Only the test of `a if cond else b` executes unconditionally.
        Expr::If(if_expr) => if_expr.test.range().contains_range(call_range),
        // Only the first operand of `and` / `or` executes unconditionally.
        Expr::BoolOp(bool_op) => bool_op
            .values
            .first()
            .is_some_and(|first| first.range().contains_range(call_range)),
        // Chained comparisons short-circuit after the first pair (`a == b != c`).
        Expr::Compare(cmp) => {
            cmp.operands.len() <= 2
                || cmp.operands[..2]
                    .iter()
                    .any(|op| op.range().contains_range(call_range))
        }
        _ => true,
    }
}

fn is_eager_in_current_stmt(stmt: &Stmt, call_range: TextRange) -> bool {
    match stmt {
        Stmt::If(branch) => branch.test.range().contains_range(call_range),
        Stmt::For(for_stmt) => for_stmt.iter.range().contains_range(call_range),
        Stmt::Match(match_stmt) => match_stmt.subject.range().contains_range(call_range),
        Stmt::Assert(_) | Stmt::Try(_) | Stmt::TypeAlias(_) => false,
        _ => true,
    }
}

fn is_unguarded_if_arm(branch: &StmtIf, stmt: &Stmt) -> bool {
    let Some(op) = main_guard_op(&branch.test) else {
        return false;
    };
    if suite_contains_stmt(&branch.body, stmt) {
        return op == CmpOp::NotEq;
    }
    // Only a bare `else:` arm of `if __name__ == "__main__":` unconditionally runs on import.
    matches!(
        branch.elif_else_clauses.as_slice(),
        [only] if only.test.is_none() && suite_contains_stmt(&only.body, stmt)
    ) && op == CmpOp::Eq
}

fn main_guard_op(expr: &Expr) -> Option<CmpOp> {
    if let Expr::UnaryOp(unary) = expr
        && unary.op == UnaryOp::Not
    {
        return match main_guard_op(&unary.operand)? {
            CmpOp::Eq => Some(CmpOp::NotEq),
            CmpOp::NotEq => Some(CmpOp::Eq),
            _ => None,
        };
    }
    let (left, &op, right) = expr.as_compare_expr()?.as_single()?;
    if !matches!(op, CmpOp::Eq | CmpOp::NotEq) {
        return None;
    }
    matches!(
        (left, right),
        (name, Expr::StringLiteral(s)) | (Expr::StringLiteral(s), name)
            if is_name(name, "__name__") && s.value.to_str() == "__main__"
    )
    .then_some(op)
}

fn suite_contains_stmt(body: &[Stmt], stmt: &Stmt) -> bool {
    body.first()
        .is_some_and(|first| stmt.start() >= first.start())
        && body.last().is_some_and(|last| stmt.end() <= last.end())
}

fn in_main_only_arm(sem: &SemanticModel<'_>, node: NodeId) -> bool {
    let stmt = sem.statement(node);
    sem.statements(node).skip(1).any(|parent| {
        let Stmt::If(branch) = parent else {
            return false;
        };
        match main_guard_op(&branch.test) {
            Some(CmpOp::Eq) => suite_contains_stmt(&branch.body, stmt),
            Some(CmpOp::NotEq) => matches!(
                branch.elif_else_clauses.as_slice(),
                [only] if only.test.is_none() && suite_contains_stmt(&only.body, stmt)
            ),
            _ => false,
        }
    })
}

fn compute_earliest_main_guard_exit(checker: &Checker<'_>) -> Option<TextSize> {
    checker.module_body().iter().find_map(|stmt| {
        let Stmt::If(branch) = stmt else {
            return None;
        };
        match main_guard_op(&branch.test) {
            Some(CmpOp::NotEq) => suite_exit_end(checker, &branch.body),
            Some(CmpOp::Eq) => match branch.elif_else_clauses.as_slice() {
                [only] if only.test.is_none() => suite_exit_end(checker, &only.body),
                _ => None,
            },
            _ => None,
        }
    })
}

fn suite_exit_end(checker: &Checker<'_>, body: &[Stmt]) -> Option<TextSize> {
    body.iter().find_map(|stmt| stmt_exit_end(checker, stmt))
}

fn stmt_exit_end(checker: &Checker<'_>, stmt: &Stmt) -> Option<TextSize> {
    match stmt {
        Stmt::Raise(_) | Stmt::Return(_) => Some(stmt.end()),
        Stmt::Expr(expr_stmt) => expr_stmt
            .value
            .as_call_expr()
            .filter(|call| is_exit_call(checker, call))
            .map(|_| stmt.end()),
        Stmt::If(branch) => {
            suite_exit_end(checker, &branch.body)?;
            let mut has_else = false;
            for clause in &branch.elif_else_clauses {
                suite_exit_end(checker, &clause.body)?;
                if clause.test.is_none() {
                    has_else = true;
                }
            }
            has_else.then(|| stmt.end())
        }
        Stmt::Try(try_stmt) => {
            if suite_exit_end(checker, &try_stmt.finalbody).is_some() {
                return Some(stmt.end());
            }
            if try_stmt.handlers.is_empty() {
                return (suite_exit_end(checker, &try_stmt.body).is_some()
                    || suite_exit_end(checker, &try_stmt.orelse).is_some())
                .then(|| stmt.end());
            }
            let body_or_else_exits = suite_exit_end(checker, &try_stmt.body).is_some()
                || suite_exit_end(checker, &try_stmt.orelse).is_some();
            let handlers_exit = try_stmt.handlers.iter().all(|handler| {
                let ExceptHandler::ExceptHandler(h) = handler;
                suite_exit_end(checker, &h.body).is_some()
            });
            (body_or_else_exits && handlers_exit).then(|| stmt.end())
        }
        _ => None,
    }
}

fn is_exit_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    if sem.matches_qualified_name(&call.func, &["sys", "exit"])
        && unambiguous_head(checker, &call.func)
        && checker.resolves_unambiguously_to_module(&call.func, "sys")
    {
        return true;
    }
    if sem.matches_qualified_name(&call.func, &["os", "_exit"])
        && unambiguous_head(checker, &call.func)
        && checker.resolves_unambiguously_to_module(&call.func, "os")
    {
        return true;
    }
    if let Some(name @ ("exit" | "quit")) = sem.resolve_builtin_symbol(&call.func) {
        return (is_name(&call.func, name) && is_unshadowed_builtin(checker, name))
            || (unambiguous_head(checker, &call.func)
                && checker.resolves_unambiguously_to_module(&call.func, "builtins"));
    }
    false
}

fn compute_earliest_member_override(
    sem: &SemanticModel<'_>,
    id: BindingId,
    member: &str,
) -> Option<TextSize> {
    let mut earliest: Option<TextSize> = None;
    for ref_id in sem.binding(id).references() {
        let reference = sem.reference(ref_id);
        let pos = reference.start();
        if earliest.is_some_and(|best| pos >= best) {
            continue;
        }
        let Some(node) = reference.expression_id() else {
            continue;
        };
        if in_main_only_arm(sem, node) {
            continue;
        }
        let is_override = match sem.expressions(node).nth(1) {
            Some(Expr::Attribute(attr)) => {
                attr.value.range() == reference.range()
                    && attr.attr.as_str() == member
                    && !attr.ctx.is_load()
            }
            Some(Expr::Call(call)) => {
                call.arguments
                    .args
                    .first()
                    .is_some_and(|arg| arg.range() == reference.range())
                    && matches!(
                        sem.resolve_builtin_symbol(&call.func),
                        Some("setattr" | "delattr")
                    )
                    && !matches!(
                        call.arguments.args.get(1),
                        Some(Expr::StringLiteral(s)) if s.value.to_str() != member
                    )
            }
            _ => false,
        };
        if is_override {
            earliest = Some(pos);
        }
    }
    earliest
}

fn compute_earliest_non_spawn_start_method(checker: &Checker<'_>) -> Option<TextSize> {
    if !checker.source().contains("set_start_method") {
        return None;
    }
    let sem = checker.semantic();
    let mut earliest: Option<TextSize> = None;
    for binding in sem.bindings.iter() {
        let Some(import) = binding.as_any_import() else {
            continue;
        };
        let is_direct = match import.qualified_name().segments() {
            ["multiprocessing", "set_start_method"] => true,
            ["multiprocessing"] => false,
            ["multiprocessing", ..] if matches!(binding.kind, BindingKind::SubmoduleImport(_)) => {
                false
            }
            _ => continue,
        };
        for ref_id in binding.references() {
            let reference = sem.reference(ref_id);
            let pos = reference.start();
            if reference.scope_id() != ScopeId::global() || earliest.is_some_and(|best| pos >= best)
            {
                continue;
            }
            let Some(node) = reference.expression_id() else {
                continue;
            };
            if in_main_only_arm(sem, node) {
                continue;
            }
            let Some(ssm_call) =
                match_set_start_method_call(sem, node, reference.range(), is_direct)
            else {
                continue;
            };
            if !is_provably_spawn_or_forkserver_start_method(checker, ssm_call) {
                earliest = Some(pos);
            }
        }
    }
    earliest
}

fn match_set_start_method_call<'a>(
    sem: &'a SemanticModel<'a>,
    node: NodeId,
    ref_range: TextRange,
    is_direct: bool,
) -> Option<&'a ExprCall> {
    let mut parents = sem.expressions(node).skip(1);
    if is_direct {
        let call = parents.next()?.as_call_expr()?;
        (call.func.range() == ref_range).then_some(call)
    } else {
        let attr = parents.next()?.as_attribute_expr()?;
        let call = parents.next()?.as_call_expr()?;
        (attr.value.range() == ref_range
            && attr.attr.as_str() == "set_start_method"
            && call.func.range() == attr.range())
        .then_some(call)
    }
}

fn is_provably_spawn_or_forkserver_start_method(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !lists_every_argument(&call.arguments) {
        return false;
    }
    call.arguments
        .find_argument_value("method", 0)
        .is_some_and(|method| is_spawn_or_forkserver_expr(checker, method))
}

fn pool_context_kind(checker: &Checker<'_>, func: &Expr) -> Option<ContextKind> {
    match func {
        Expr::Name(_) => {
            multiprocessing_member(checker, func, "Pool").then_some(ContextKind::Default)
        }
        Expr::Attribute(attr) if attr.attr.as_str() == "Pool" => match attr.value.as_ref() {
            Expr::Call(ctx_call) => get_context_kind(checker, ctx_call),
            Expr::Name(_) => {
                if multiprocessing_member(checker, func, "Pool") {
                    Some(ContextKind::Default)
                } else if unambiguous_head(checker, attr.value.as_ref()) {
                    single_context_binding_kind(checker, attr.value.as_ref())
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn get_context_kind(checker: &Checker<'_>, call: &ExprCall) -> Option<ContextKind> {
    if !multiprocessing_member(checker, &call.func, "get_context")
        || !lists_every_argument(&call.arguments)
    {
        return None;
    }
    if let Some(receiver) = call
        .func
        .as_attribute_expr()
        .and_then(|attr| attr.value.as_name_expr())
    {
        let cache = checker
            .multiprocessing_cache
            .get_or_init(|| ModuleCache::build(checker));
        if cache.has_prior_member_override(checker, receiver, "get_context", call.start()) {
            return None;
        }
    }
    if call.arguments.is_empty() {
        return Some(ContextKind::Default);
    }
    if call.arguments.len() != 1 {
        return None;
    }
    let method = call.arguments.find_argument_value("method", 0)?;
    if is_none_expr(checker, method) {
        Some(ContextKind::Default)
    } else if is_spawn_or_forkserver_expr(checker, method) {
        Some(ContextKind::SpawnOrForkserver)
    } else {
        None
    }
}

fn single_context_binding_kind(checker: &Checker<'_>, receiver: &Expr) -> Option<ContextKind> {
    let found = Cell::new(None);
    let ok = checker.all_assignments_match(receiver, |rhs| {
        let Some(kind) = rhs
            .as_call_expr()
            .and_then(|c| get_context_kind(checker, c))
        else {
            return false;
        };
        found.set(Some(kind));
        true
    });
    ok.then(|| found.get()).flatten()
}

fn is_none_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr.is_none_literal_expr()
        || (unambiguous_head(checker, expr)
            && checker.all_assignments_match(expr, Expr::is_none_literal_expr))
}

fn is_spawn_or_forkserver_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_spawn_or_forkserver_literal(expr)
        || (unambiguous_head(checker, expr)
            && checker.all_assignments_match(expr, is_spawn_or_forkserver_literal))
}

fn is_spawn_or_forkserver_literal(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::StringLiteral(s) if matches!(s.value.to_str(), "spawn" | "forkserver")
    )
}
