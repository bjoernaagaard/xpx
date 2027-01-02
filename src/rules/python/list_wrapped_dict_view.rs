use ruff_python_ast::helpers::map_subscript;
use ruff_python_ast::{CmpOp, Expr, ExprCompare, ExprName, Operator, Stmt, StmtClassDef};
use ruff_python_semantic::analyze::{class, typing, visibility};
use ruff_python_semantic::{Binding, BindingId, BindingKind, ScopeKind, SemanticModel};
use ruff_text_size::Ranged;
use rustc_hash::FxHashSet;

use super::{bound_parameter, is_builtin};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{builtin_argument, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/list-wrapped-dict-view",
    name: "list-wrapped-dict-view",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Avoid copying mapping keys into a list for a membership test.",
};

const MESSAGE: &str = "This membership test copies all keys into a list. For a hashable key and ordinary dict membership semantics, test the mapping directly.";
type Seen = FxHashSet<BindingId>;

pub fn check(checker: &mut Checker<'_>, cmp: &ExprCompare) {
    let Some((probe, CmpOp::In | CmpOp::NotIn, rhs)) = cmp.as_single() else {
        return;
    };
    let Some((attr, args)) = builtin_argument(checker, rhs, "list").and_then(method_call) else {
        return;
    };
    let (Some(call), sem) = (rhs.as_call_expr(), checker.semantic()) else {
        return;
    };
    if attr.attr.as_str() == "keys"
        && args.is_empty()
        && !sem.in_annotation()
        && !sem.in_type_alias_value()
        && is_builtin(checker, &call.func, "list")
        && !is_unhashable_expr(
            sem,
            probe,
            0,
            &std::cell::Cell::new(64),
            &mut Seen::default(),
        )
        && !has_override(checker, &attr.value, 0, &mut Seen::default())
    {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn any_ann(sem: &SemanticModel<'_>, expr: &Expr, pred: &impl Fn(&Expr) -> bool) -> bool {
    let mut hit = pred(expr);
    if !hit {
        typing::traverse_union_and_optional(&mut |m, _| hit = hit || pred(m), sem, expr);
    }
    hit
}

fn name_matches(
    sem: &SemanticModel<'_>,
    name: &ExprName,
    seen: &mut Seen,
    on_binding: impl Fn(&Binding<'_>) -> bool,
    mut on_value: impl FnMut(&Expr, &mut Seen) -> bool,
    on_annotation: impl Fn(&Expr) -> bool,
) -> bool {
    let Some(bid) = sem.resolve_name(name) else {
        return false;
    };
    let binding = sem.binding(bid);
    let scope = &sem.scopes[binding.scope];
    // A competing definition makes either the key or the receiver ambiguous.
    if scope.get(&name.id) != Some(bid) || scope.shadowed_binding(bid).is_some() {
        return true;
    }
    if !seen.insert(bid) {
        return false;
    }
    on_binding(binding)
        || typing::find_binding_value(binding, sem).is_some_and(|v| on_value(v, seen))
        || match (&binding.kind, binding.statement(sem)) {
            (BindingKind::Argument, Some(Stmt::FunctionDef(f))) => {
                bound_parameter(&f.parameters, binding).is_some_and(|p| {
                    p.annotation().is_some_and(on_annotation)
                        || p.default().is_some_and(|d| on_value(d, seen))
                })
            }
            (BindingKind::Annotation | BindingKind::Assignment, Some(Stmt::AnnAssign(a))) => {
                on_annotation(&a.annotation)
            }
            _ => false,
        }
}

fn is_unhashable_type(sem: &SemanticModel<'_>, expr: &Expr) -> bool {
    let base = map_subscript(expr);
    if typing::is_mutable_func(base, sem) {
        return !sem.matches_qualified_name(base, &["collections", "UserString"]);
    }
    sem.resolve_qualified_name(base)
        .is_some_and(|qn| match qn.segments() {
            ["" | "builtins", "bytearray"] | ["" | "builtins", "dict", "fromkeys"] => true,
            ["collections", "abc", m] => {
                matches!(*m, "MutableSequence" | "MutableMapping" | "MutableSet")
            }
            ["typing" | "typing_extensions", m] => {
                m.starts_with("Mutable")
                    || matches!(*m, "List" | "Dict" | "Set" | "DefaultDict")
                    || matches!(*m, "OrderedDict" | "Counter" | "Deque" | "ChainMap")
            }
            _ => false,
        })
}

fn take_budget(budget: &std::cell::Cell<u16>) -> bool {
    let rem = budget.get();
    if rem == 0 {
        return false;
    }
    budget.set(rem - 1);
    true
}

fn is_unhashable_expr(
    sem: &SemanticModel<'_>,
    expr: &Expr,
    d: u8,
    budget: &std::cell::Cell<u16>,
    seen: &mut Seen,
) -> bool {
    use Operator::{Add, BitAnd, BitOr, BitXor, Mult, Sub};
    if !take_budget(budget) {
        return true;
    }
    if d >= 8 {
        return false;
    }
    if let Expr::Name(n) = expr {
        return name_matches(
            sem,
            n,
            seen,
            |b| {
                matches!(sem.scopes[b.scope].kind, ScopeKind::Function(f)
                if f.parameters.kwarg.as_ref().is_some_and(|kw| kw.name.range() == b.range()))
            },
            |e, s| is_unhashable_expr(sem, e, d + 1, budget, s),
            |a| is_unhashable_ann(sem, a, d + 1, budget),
        );
    }
    let mut rec = |e: &Expr| is_unhashable_expr(sem, e, d + 1, budget, seen);
    match expr {
        Expr::Call(c) => {
            if let [iterable] = &*c.arguments.args
                && sem.match_builtin_expr(&c.func, "tuple")
            {
                return match iterable {
                    Expr::List(l) => l.elts.iter().any(rec),
                    Expr::Tuple(t) => t.elts.iter().any(rec),
                    _ => false,
                };
            }
            is_unhashable_type(sem, &c.func)
                || (c.arguments.is_empty()
                    && c.func
                        .as_attribute_expr()
                        .is_some_and(|a| a.attr.as_str() == "copy" && rec(&a.value)))
        }
        _ if typing::is_mutable_expr(expr, sem) => true,
        Expr::Subscript(s) if s.slice.is_slice_expr() => rec(&s.value),
        Expr::Tuple(t) => t.elts.iter().any(rec),
        Expr::Named(n) => rec(&n.value),
        Expr::If(b) => rec(&b.body) || rec(&b.orelse),
        Expr::BinOp(b) if matches!(b.op, Add | Mult | BitOr | BitAnd | Sub | BitXor) => {
            rec(&b.left) || rec(&b.right)
        }
        _ => false,
    }
}

fn is_unhashable_ann(
    sem: &SemanticModel<'_>,
    expr: &Expr,
    d: u8,
    budget: &std::cell::Cell<u16>,
) -> bool {
    if !take_budget(budget) {
        return true;
    }
    let rec = |e: &Expr| is_unhashable_ann(sem, e, d + 1, budget);
    d < 8
        && any_ann(sem, expr, &|m| {
            if !take_budget(budget) {
                return true;
            }
            match m {
                Expr::Subscript(s)
                    if sem.match_builtin_expr(&s.value, "tuple")
                        || sem.match_typing_expr(&s.value, "Tuple") =>
                {
                    s.slice
                        .as_tuple_expr()
                        .map_or_else(|| rec(&s.slice), |t| t.elts.iter().any(rec))
                }
                _ => is_unhashable_type(sem, m),
            }
        })
}

fn class_overrides(checker: &Checker<'_>, cls: &StmtClassDef) -> bool {
    const MAX_SUPER_CLASSES: usize = 32;
    if cls
        .arguments
        .as_ref()
        .is_some_and(|args| args.args.len() > MAX_SUPER_CLASSES)
    {
        return true;
    }
    let sem = checker.semantic();
    let visited = std::cell::Cell::new(0usize);
    class::any_super_class(cls, sem, |c| {
        let count = visited.get() + 1;
        visited.set(count);
        count > MAX_SUPER_CLASSES
            || c.arguments
                .as_ref()
                .is_some_and(|args| args.args.len() > MAX_SUPER_CLASSES)
            || checker.scope_id_for_range(c.range()).is_some_and(|sid| {
                sem.scopes[sid].has("keys") || sem.scopes[sid].has("__contains__")
            })
    })
}

fn expr_class_overrides(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    if sem.matches_qualified_name(expr, &["sqlite3", "Row"])
        && checker.resolves_unambiguously_to_module(expr, "sqlite3")
    {
        return true;
    }
    let constructor = match expr {
        Expr::Name(name) => sem.resolve_name(name),
        Expr::Attribute(attr) => sem
            .lookup_attribute(expr)
            .filter(|&id| !matches!(sem.binding(id).kind, BindingKind::FunctionDefinition(_)))
            // A class method may also construct an instance, e.g. Fold.fromkeys(keys).
            .or_else(|| sem.lookup_attribute(map_subscript(&attr.value))),
        _ => None,
    };
    let Some(id) = constructor else { return false };
    let binding = sem.binding(id);
    if sem.scopes[binding.scope].shadowed_binding(id).is_some() {
        return true;
    }
    // Follow one assignment only: even cyclic aliases terminate here.
    let Some(value) = typing::find_binding_value(binding, sem) else {
        return binding_overrides(checker, binding);
    };
    let target = match map_subscript(value) {
        Expr::Name(name) => sem.resolve_name(name),
        attr @ Expr::Attribute(_) => sem.lookup_attribute_in_scope(attr, binding.scope),
        _ => None,
    };
    target.is_some_and(|id| binding_overrides(checker, sem.binding(id)))
}

fn binding_overrides(checker: &Checker<'_>, binding: &Binding<'_>) -> bool {
    let sem = checker.semantic();
    match (&binding.kind, binding.statement(sem)) {
        (BindingKind::ClassDefinition(_), Some(Stmt::ClassDef(c))) => class_overrides(checker, c),
        (BindingKind::Argument, Some(Stmt::FunctionDef(f))) => {
            f.parameters.posonlyargs.first().or(f.parameters.args.first()).is_some_and(|p| p.name().range() == binding.range())
                && !visibility::is_staticmethod(&f.decorator_list, sem)
                && sem.scopes.ancestor_ids(binding.scope).nth(1).is_some_and(|pid| {
                    matches!(sem.scopes[pid].kind, ScopeKind::Class(c) if class_overrides(checker, c))
                })
        }
        _ => false,
    }
}

fn has_override(checker: &Checker<'_>, expr: &Expr, d: u8, seen: &mut Seen) -> bool {
    if d >= 8 {
        return false;
    }
    let sem = checker.semantic();
    if let Expr::Name(n) = expr {
        return name_matches(
            sem,
            n,
            seen,
            |b| binding_overrides(checker, b),
            |e, s| has_override(checker, e, d + 1, s),
            |a| any_ann(sem, a, &|m| expr_class_overrides(checker, map_subscript(m))),
        );
    }
    let mut rec = |e: &Expr| has_override(checker, e, d + 1, seen);
    match expr {
        Expr::Named(n) => rec(&n.value),
        Expr::If(b) => rec(&b.body) || rec(&b.orelse),
        Expr::Call(c) => expr_class_overrides(checker, map_subscript(&c.func)),
        _ => false,
    }
}
