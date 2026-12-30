use ruff_python_ast::{Expr, Stmt, StmtWhile};
use ruff_python_semantic::{ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::method_call;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/front-pop-in-loop",
    name: "front-pop-in-loop",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid repeatedly shifting list contents by removing the first item.",
};

pub fn check(checker: &mut Checker<'_>, loop_stmt: &StmtWhile) {
    let Expr::Name(test) = loop_stmt.test.as_ref() else {
        return;
    };
    let value = match loop_stmt.body.first() {
        Some(Stmt::Expr(stmt)) => stmt.value.as_ref(),
        Some(Stmt::Assign(stmt)) if stmt.targets.len() == 1 => stmt.value.as_ref(),
        Some(Stmt::AnnAssign(stmt)) => {
            let Some(value) = stmt.value.as_deref() else {
                return;
            };
            value
        }
        _ => return,
    };
    let Some((attr, arguments)) = method_call(value) else {
        return;
    };
    let [index] = arguments.args.as_ref() else {
        return;
    };
    let sem = checker.semantic();
    if attr.attr.as_str() != "pop"
        || !matches!(attr.value.as_ref(), Expr::Name(name) if name.id == test.id)
        || !arguments.keywords.is_empty()
        || !super::integer(index, 0)
        || !matches!(sem.current_scope().kind, ScopeKind::Function(_))
        || !sem.current_scope().has(test.id.as_str())
        || !checker.all_assignments_match(&attr.value, |expr| match expr {
            Expr::List(_) => true,
            Expr::Call(call) => {
                sem.match_builtin_expr(&call.func, "list")
                    && (matches!(call.func.as_ref(), Expr::Name(name) if name.id == "list")
                        && sem.has_builtin_binding("list")
                        && !sem.global_scope().uses_star_imports()
                        && !checker.externally_rebound(ScopeId::global(), "list")
                        || checker.resolves_unambiguously_to_module(&call.func, "builtins"))
            }
            _ => false,
        })
    {
        return;
    }
    checker.report(
        &RULE,
        value.range(),
        "Removing the first list item shifts the remaining items. For a FIFO queue, use collections.deque and popleft().",
    );
}
