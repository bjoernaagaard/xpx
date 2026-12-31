use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/redundant-sparse-array-wrapper",
    name: "redundant-sparse-array-wrapper",
    pack: Pack::Scipy,
    severity: Severity::Hint,
    fix_safety: FixSafety::None,
    summary: "Drop a redundant sparse array constructor after kron, triu or tril.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, constructor: &str) {
    let [Expr::Call(inner)] = &*call.arguments.args else {
        return;
    };
    let (format, label) = if constructor == "csr_array" {
        ("csr", "CSR")
    } else {
        ("csc", "CSC")
    };
    if !call.arguments.keywords.is_empty()
        || inner.arguments.keywords.len() != 1
        || !inner
            .arguments
            .find_keyword("format")
            .is_some_and(|kw| super::plain_string(&kw.value, format))
        || super::in_compat_code(checker)
    {
        return;
    }
    let Some(operation) = sparse_member(checker, inner) else {
        return;
    };
    // A format alone doesn't select the array family: matrix-only inputs yield a matrix.
    let array_result = match (operation, &*inner.arguments.args) {
        ("kron", [a, b]) => array_operand(checker, a) || array_operand(checker, b),
        ("triu" | "tril", [Expr::Call(arg)]) => {
            matches!(sparse_member(checker, arg), Some("csr_array" | "csc_array"))
        }
        _ => false,
    };
    if array_result {
        checker.report(
            &RULE,
            call.range(),
            format!(
                "On SciPy 1.18, {operation} with this sparse array and format='{format}' already \
                 returns a {label} array. Drop the outer {constructor} call unless you need it for typing."
            ),
        );
    }
}

fn sparse_member<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<&'a str> {
    let name = checker.semantic().resolve_qualified_name(&call.func)?;
    let ["scipy", "sparse", member] = name.segments() else {
        return None;
    };
    (lists_every_argument(&call.arguments)
        && checker.resolves_unambiguously_to_module(&call.func, "scipy"))
    .then_some(*member)
}

fn array_operand<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if let Expr::Call(call) = expr {
        return matches!(
            sparse_member(checker, call),
            Some("eye_array" | "diags_array" | "csr_array" | "csc_array")
        );
    }
    let Expr::Name(name) = expr else {
        return false;
    };
    let semantic = checker.semantic();
    let Some(id) = semantic.only_binding(name) else {
        return false;
    };
    let scope = semantic.current_scope();
    // `only_binding` excludes earlier bindings; the scope's final binding rules out later ones.
    scope.kind.is_function()
        && semantic.binding(id).scope == semantic.scope_id
        && scope.get(&name.id) == Some(id)
        && checker.all_assignments_match(expr, |value| {
            value.end() < expr.start()
                && matches!(value, Expr::Call(call) if sparse_member(checker, call) == Some("eye_array"))
        })
}
