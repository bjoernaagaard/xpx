use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/json-without-type",
    name: "json-without-type",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Return a named shape from JSON decoding.",
};

const MESSAGE: &str = "This returns untyped JSON data to the caller, so nothing names the shape of the data. Validate or extract fields into a typed structure (such as a dataclass, TypedDict, or NamedTuple).";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    let Stmt::Return(ret) = sem.current_statement() else {
        return;
    };
    let Some(mut value) = ret.value.as_deref() else {
        return;
    };
    if !super::module_member(checker, &call.func, "json", "loads")
        && !super::module_member(checker, &call.func, "json", "load")
    {
        return;
    }
    for _ in 0..2 {
        let Expr::Subscript(sub) = value else { break };
        value = &sub.value;
    }
    if value.range() != call.range() {
        return;
    }
    if has_concrete_return_annotation(checker) {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}

fn has_concrete_return_annotation(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    let ScopeKind::Function(func) = sem.current_scope().kind else {
        return false;
    };
    let Some(ret) = func.returns.as_deref() else {
        return false;
    };
    !is_untyped_json_annotation(ret)
}

fn is_untyped_json_annotation(expr: &Expr) -> bool {
    match expr {
        Expr::Subscript(sub) => {
            matches!(
                last_identifier(&sub.value),
                Some("dict" | "Dict" | "Mapping")
            ) && matches!(
                sub.slice.as_ref(),
                Expr::Tuple(t) if t.elts.iter().any(|e| matches!(last_identifier(e), Some("Any" | "object")))
            )
        }
        _ => matches!(
            last_identifier(expr),
            Some("Any" | "object" | "dict" | "Dict")
        ),
    }
}
