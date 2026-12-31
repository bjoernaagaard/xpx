use ruff_python_ast::{Expr, ExprCall, ExprName, Number};
use ruff_python_semantic::{BindingId, ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, previous_siblings};

const MAX_DIMENSION: u16 = 16_383;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/triangular-ones",
    name: "triangular-ones",
    pack: Pack::Numpy,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Build a square lower triangle directly with np.tri.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some((alias, dim)) = match_triangular_ones(checker, call) else {
        return;
    };
    checker.report(
        &RULE,
        call.range(),
        format!(
            "Use `{alias}.tri({dim})` to build the lower triangle without first allocating a square of ones."
        ),
    );
}

fn match_triangular_ones<'a>(checker: &Checker<'a>, call: &ExprCall) -> Option<(&'a str, &'a str)> {
    let (tril_mod, tril_id) = numpy_module(checker, call, "tril")?;
    let ones = super::one_arg(call)?.as_call_expr()?;
    let (_, ones_id) = numpy_module(checker, ones, "ones")?;
    let [first, second] = super::one_arg(ones)?.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    let (alias, dim) = (checker.slice(tril_mod), checker.slice(first));
    (tril_id == ones_id
        && same_square_dim(checker, first, second).is_some()
        && !super::has_comment(checker, tril_mod)
        && !super::has_comment(checker, first)
        && !alias.contains(['\n', '\r'])
        && !dim.contains(['\n', '\r']))
    .then_some((alias, dim))
}

fn numpy_module<'a>(
    checker: &Checker<'_>,
    call: &'a ExprCall,
    member: &str,
) -> Option<(&'a ExprName, BindingId)> {
    let attr = super::numpy_attr(checker, &call.func)?;
    let module = attr.value.as_name_expr()?;
    let sem = checker.semantic();
    let id = sem.resolve_name(module)?;
    (attr.attr.as_str() == member
        && !sem.scopes[sem.binding(id).scope].kind.is_class()
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
        && sem.matches_qualified_name(&call.func, &["numpy", member]))
    .then_some((module, id))
}

fn same_square_dim(checker: &Checker<'_>, first: &Expr, second: &Expr) -> Option<()> {
    if let (Some(a), Some(b)) = (small_int(first), small_int(second)) {
        return (a == b).then_some(());
    }
    let (a, b) = (first.as_name_expr()?, second.as_name_expr()?);
    let sem = checker.semantic();
    let (id_a, id_b) = (sem.resolve_name(a)?, sem.resolve_name(b)?);
    let binding = sem.binding(id_a);
    let mut bindings = sem.current_scope().get_all(a.id.as_str());
    let stmt = binding.statement(sem)?;
    let suite = current_suite(checker)?;
    (matches!(sem.current_scope().kind, ScopeKind::Function(_))
        && id_a == id_b
        && sem.only_binding(a) == Some(id_a)
        && binding.scope == sem.scope_id
        && bindings.next() == Some(id_a)
        && bindings.next().is_none()
        && previous_siblings(&suite)
            .iter()
            .any(|s| s.range() == stmt.range())
        && checker.all_assignments_match(first, |rhs| {
            small_int(rhs).is_some() || is_builtin_len_call(checker, rhs)
        }))
    .then_some(())
}

fn small_int(expr: &Expr) -> Option<u16> {
    match &expr.as_number_literal_expr()?.value {
        Number::Int(value) => value.as_u16().filter(|&n| n <= MAX_DIMENSION),
        _ => None,
    }
}

fn is_builtin_len_call(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Some(call) = expr.as_call_expr().filter(|c| super::one_arg(c).is_some()) else {
        return false;
    };
    let sem = checker.semantic();
    sem.match_builtin_expr(&call.func, "len")
        && ((matches!(call.func.as_ref(), Expr::Name(n) if n.id == "len")
            && sem.has_builtin_binding("len")
            && !sem.global_scope().uses_star_imports()
            && !checker.externally_rebound(ScopeId::global(), "len"))
            || checker.resolves_unambiguously_to_module(&call.func, "builtins"))
}
