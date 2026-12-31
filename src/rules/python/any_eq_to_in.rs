use ruff_python_ast::{CmpOp, Expr, ExprCall, Stmt, UnaryOp};
use ruff_python_semantic::{BindingKind, ScopeId};
use ruff_text_size::{Ranged, TextSize};

use super::{bound_parameter, contradicts_int, is_builtin, is_int_call, range_bounds};
use crate::checker::{Checker, expr_head_name};
use crate::edits::{has_class_scope_name_collision, is_unconditional_in_scope};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, is_integer_literal};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/any-eq-to-in",
    name: "any-eq-to-in",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Replace a pure equality generator inside any() with a membership test.",
};

const MESSAGE: &str = "For stable values with ordinary equality, replace this equality generator with a membership test. Membership evaluates the needle once; keep the generator for observable descriptor reads or special comparison semantics.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let ([Expr::Generator(gen_expr)], []) = (&*call.arguments.args, &*call.arguments.keywords)
    else {
        return;
    };
    let ([comp], Expr::Compare(cmp)) = (gen_expr.generators.as_slice(), gen_expr.elt.as_ref())
    else {
        return;
    };
    let (Expr::Name(target), [CmpOp::Eq], [left, right]) =
        (&comp.target, cmp.ops.as_ref(), cmp.operands.as_ref())
    else {
        return;
    };
    let needle = match (left, right) {
        (Expr::Name(lhs), other) if lhs.id == target.id => other,
        (other, Expr::Name(rhs)) if rhs.id == target.id => other,
        _ => return,
    };
    let sem = checker.semantic();
    let ok_needle = is_str_or_int(needle)
        || expr_head_name(needle).is_some_and(|head| {
            let scope = sem.current_scope();
            head.id != target.id
                && !has_class_scope_name_collision(sem, head.id.as_str())
                && !(scope.kind.is_class() && scope.has(head.id.as_str()))
        });
    if comp.is_async
        || !comp.ifs.is_empty()
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || has_class_scope_name_collision(sem, target.id.as_str())
        || !ok_needle
        || !is_builtin(checker, &call.func, "any")
    {
        return;
    }
    if is_constant_sequence(&comp.iter)
        || (range_bounds(checker, &comp.iter).is_some()
            && is_proven_int(checker, needle, call.start()))
    {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn strip_sign(expr: &Expr) -> &Expr {
    match expr {
        Expr::UnaryOp(u) if matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) => &u.operand,
        other => other,
    }
}

fn is_int_const(expr: &Expr) -> bool {
    is_integer_literal(strip_sign(expr))
}

fn is_str_or_int(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(_)) || is_int_const(expr)
}

fn is_constant_sequence(expr: &Expr) -> bool {
    let elts = match expr {
        Expr::List(l) => l.elts.as_slice(),
        Expr::Tuple(t) => t.elts.as_slice(),
        _ => return false,
    };
    !elts.is_empty() && elts.iter().all(is_str_or_int)
}

fn is_proven_int(checker: &Checker<'_>, needle: &Expr, call_start: TextSize) -> bool {
    if is_int_const(needle) {
        return true;
    }
    let (Expr::Name(name), Some(scope)) = (needle, checker.eager_head_binding_scope(needle)) else {
        return false;
    };
    let (sem, id) = (checker.semantic(), name.id.as_str());
    let mut bindings = sem.scopes[scope]
        .get_all(id)
        .filter(|&b| !sem.binding(b).kind.is_builtin());
    let (Some(bid), None) = (bindings.next(), bindings.next()) else {
        return false;
    };
    let binding = sem.binding(bid);
    if sem.rebinding_scopes(bid).is_some()
        || checker.externally_rebound(scope, id)
        || sem.scopes[scope].uses_star_imports()
        || checker.is_shadowed_by_active_type_param(id, Some(scope))
        || ambiguous_class_binding(checker, needle)
    {
        return false;
    }
    match (&binding.kind, binding.statement(sem)) {
        (BindingKind::Argument, Some(Stmt::FunctionDef(func))) => {
            let parent = sem
                .scopes
                .ancestor_ids(scope)
                .nth(1)
                .unwrap_or_else(ScopeId::global);
            bound_parameter(&func.parameters, binding).is_some_and(|p| {
                !p.default().is_some_and(|v| contradicts_int(checker, v))
                    && p.annotation()
                        .is_some_and(|a| is_int_ann(checker, a, parent))
            })
        }
        (BindingKind::Assignment, Some(stmt @ Stmt::Assign(a))) => {
            is_unconditional_in_scope(checker, scope, stmt)
                && stmt.end() <= call_start
                && matches!(a.targets.as_slice(), [Expr::Name(t)] if t.id.as_str() == id)
                && (is_int_const(&a.value)
                    || a.value.as_call_expr().is_some_and(|call| {
                        checker.with_eval_scope(scope, || is_int_call(checker, call))
                    }))
        }
        (BindingKind::Assignment, Some(stmt @ Stmt::AnnAssign(a))) => {
            is_unconditional_in_scope(checker, scope, stmt)
                && stmt.end() <= call_start
                && a.simple
                && a.value
                    .as_deref()
                    .is_some_and(|v| !contradicts_int(checker, v))
                && is_int_ann(checker, &a.annotation, scope)
        }
        _ => false,
    }
}

fn is_int_ann(checker: &Checker<'_>, ann: &Expr, scope: ScopeId) -> bool {
    let sem = checker.semantic();
    !(sem.scopes[scope].kind.is_class()
        && expr_head_name(ann).is_some_and(|h| sem.scopes[scope].has(&h.id)))
        && checker.with_eval_scope(scope, || is_builtin(checker, ann, "int"))
}
