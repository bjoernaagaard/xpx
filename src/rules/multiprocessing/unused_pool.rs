use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{Imported, Modules, SemanticModel};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_unshadowed_builtin, lists_every_argument};

use super::{MAX_RECEIVER_REFERENCES, has_member_override, in_main_guard, is_pool};

pub static RULE: RuleMeta = RuleMeta {
    id: "multiprocessing/unused-pool",
    name: "unused-pool",
    pack: Pack::Multiprocessing,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Remove an unused process pool.",
};

// Bare module bindings can be imported by other modules even without __all__.
fn directly_in_main_guard(checker: &Checker<'_>, stmt: &Stmt) -> bool {
    let sem = checker.semantic();
    let mut parents = sem.current_statements().skip(1);
    sem.current_scope().kind.is_module()
        && parents
            .next()
            .is_some_and(|parent| in_main_guard(stmt, parent))
        && parents.next().is_none()
        && is_unshadowed_builtin(checker, "__name__")
}

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt, call: &ExprCall) {
    if !directly_in_main_guard(checker, stmt) {
        return;
    }
    let sem = checker.semantic();
    let scope = sem.current_scope();
    // Exports and dynamic namespace lookups can use a name without a load of that binding.
    if checker.externally_rebound(sem.scope_id, "__all__")
        || sem.seen_module(Modules::BUILTINS)
        || ["__all__", "globals", "locals", "vars", "eval", "exec"]
            .iter()
            .any(|name| scope.has(name))
    {
        return;
    }
    let args = &call.arguments;
    if !lists_every_argument(args)
        || args.find_argument_value("initializer", 1).is_some()
        || (!args.args.is_empty() && args.find_keyword("processes").is_some())
        || args.keywords.iter().any(|kw| {
            !matches!(
                kw.arg.as_deref(),
                Some("processes" | "initargs" | "maxtasksperchild")
            )
        })
        || !is_pool(checker, &call.func)
        || has_member_override(checker, &call.func, "Pool")
        || uses_sys_modules(sem)
    {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        "This starts worker processes but never submits work. Remove the unused pool. Preserve any side effects of evaluating its arguments.",
    );
}

fn uses_sys_modules(sem: &SemanticModel<'_>) -> bool {
    // Ruff has no Modules flag for sys. Decline oversized scans rather than
    // repeatedly walking an unbounded binding table for each candidate.
    const MAX_BINDINGS: usize = 4096;
    if sem.bindings.len() > MAX_BINDINGS {
        return true;
    }
    sem.bindings.iter().any(|binding| {
        let Some(import) = binding.as_any_import() else {
            return false;
        };
        match import.qualified_name().segments() {
            ["sys", "modules"] => return true,
            ["sys"] => (),
            _ => return false,
        }
        if binding.references.len() > MAX_RECEIVER_REFERENCES {
            return true;
        }
        binding.references().any(|id| {
            let Some(node) = sem.reference(id).expression_id() else {
                return false;
            };
            matches!(sem.expressions(node).nth(1), Some(Expr::Attribute(attr)) if attr.attr.as_str() == "modules")
        })
    })
}
