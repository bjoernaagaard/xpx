use ruff_python_ast::{Expr, ExprBinOp, ExprCall};
use ruff_python_semantic::{ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, lists_every_argument, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/sparse-matrix-star-matmul",
    name: "sparse-matrix-star-matmul",
    pack: Pack::Scipy,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Spell sparse matrix multiplication with @.",
};

const MESSAGE: &str = "Here * multiplies sparse matrices, but on sparse arrays it multiplies entries. Use @ to keep matrix multiplication explicit.";

pub fn check(checker: &mut Checker<'_>, bin: &ExprBinOp) {
    let sem = checker.semantic();
    if sem.in_annotation() || sem.in_type_alias_value() {
        return;
    }
    if is_proven_sparse_matrix(checker, &bin.left) && is_proven_sparse_matrix(checker, &bin.right) {
        checker.report(&RULE, bin.range(), MESSAGE);
    }
}

fn is_proven_sparse_matrix(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_matrix_expr(checker, expr)
        || is_assigned_matrix(checker, expr, |rhs| is_matrix_expr(checker, rhs))
}

fn is_matrix_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    if is_legacy_sparse_matrix_call(checker, expr) {
        return true;
    }
    let Some((attr, _)) = method_call(expr) else {
        return false;
    };
    matches!(attr.attr.as_str(), "tocsr" | "tocsc") && is_direct_matrix_origin(checker, &attr.value)
}

fn is_direct_matrix_origin(checker: &Checker<'_>, expr: &Expr) -> bool {
    if is_legacy_sparse_matrix_call(checker, expr) {
        return true;
    }
    let Some((name, scope)) = resolvable_assigned_name(checker, expr) else {
        return false;
    };
    // Require a single binding before descending so nested receiver lookups stay O(1).
    checker.semantic().scopes[scope]
        .get_all(name)
        .nth(1)
        .is_none()
        && checker.all_assignments_match(expr, |rhs| is_legacy_sparse_matrix_call(checker, rhs))
}

fn is_assigned_matrix<'a>(
    checker: &Checker<'a>,
    expr: &Expr,
    pred: impl Fn(&'a Expr) -> bool,
) -> bool {
    const MAX_BINDINGS: usize = 16;
    let Some((name, scope)) = resolvable_assigned_name(checker, expr) else {
        return false;
    };
    checker.semantic().scopes[scope]
        .get_all(name)
        .nth(MAX_BINDINGS)
        .is_none()
        && checker.all_assignments_match(expr, pred)
}

fn resolvable_assigned_name<'a>(
    checker: &Checker<'_>,
    expr: &'a Expr,
) -> Option<(&'a str, ScopeId)> {
    let Expr::Name(name) = expr else {
        return None;
    };
    let sem = checker.semantic();
    let scope = checker.eager_head_binding_scope(expr)?;
    if sem.scopes[scope].uses_star_imports()
        || checker.is_shadowed_by_active_type_param(name.id.as_str(), Some(scope))
        || has_class_scope_name_collision(sem, name.id.as_str())
        || in_current_class_body(checker, expr) && ambiguous_class_binding(checker, expr)
    {
        return None;
    }
    Some((name.id.as_str(), scope))
}

fn is_legacy_sparse_matrix_call(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Some((head, scope)) =
        expr_head_name(&call.func).zip(checker.eager_head_binding_scope(&call.func))
    else {
        return false;
    };
    let sem = checker.semantic();
    is_legacy_sparse_matrix_callee(checker, call)
        && checker.resolves_unambiguously_to_module(&call.func, "scipy")
        && !checker.is_shadowed_by_active_type_param(head.id.as_str(), Some(scope))
        && !has_class_scope_name_collision(sem, head.id.as_str())
        && !(in_current_class_body(checker, &call.func)
            && ambiguous_class_binding(checker, &call.func))
}

fn is_legacy_sparse_matrix_callee(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Some(qn) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let ["scipy", "sparse", member] = qn.segments() else {
        return false;
    };
    match *member {
        "csr_matrix" | "csc_matrix" | "coo_matrix" | "bsr_matrix" | "dia_matrix" | "dok_matrix"
        | "lil_matrix" => true,
        "random" | "rand" | "diags" => has_proven_sparse_matrix_format(call, 3),
        "eye" | "spdiags" => has_proven_sparse_matrix_format(call, 4),
        _ => false,
    }
}

fn has_proven_sparse_matrix_format(call: &ExprCall, format_index: usize) -> bool {
    if !lists_every_argument(&call.arguments) {
        return false;
    }
    match call.arguments.find_argument_value("format", format_index) {
        None | Some(Expr::NoneLiteral(_)) => true,
        Some(Expr::StringLiteral(s)) => matches!(
            s.value.to_str(),
            "csr" | "csc" | "coo" | "bsr" | "dia" | "dok" | "lil"
        ),
        Some(_) => false,
    }
}

fn in_current_class_body(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(
        checker.semantic().current_scope().kind,
        ScopeKind::Class(class) if class.range().contains_range(expr.range())
    )
}
