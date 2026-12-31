use ruff_python_ast::traversal::EnclosingSuite;
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, is_unshadowed_builtin, previous_siblings};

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
    let (alias, tril_id) = super::numpy_member(checker, &call.func, "tril")?;
    let ones = super::one_arg(call)?.as_call_expr()?;
    let (_, ones_id) = super::numpy_member(checker, &ones.func, "ones")?;
    let [first, second] = super::one_arg(ones)?.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    (tril_id == ones_id && same_square_dim(checker, first, second).is_some())
        .then_some((alias, checker.slice(first)))
}

fn same_square_dim(checker: &Checker<'_>, first: &Expr, second: &Expr) -> Option<()> {
    if let (Some(a), Some(b)) = (small_int(first), small_int(second)) {
        return (a == b).then_some(());
    }
    let (a, b) = (first.as_name_expr()?, second.as_name_expr()?);
    let sem = checker.semantic();
    let (id_a, id_b) = (sem.resolve_name(a)?, sem.resolve_name(b)?);
    let binding = sem.binding(id_a);
    let stmt = binding.statement(sem)?;
    let suite = current_suite(checker)?;
    (matches!(sem.current_scope().kind, ScopeKind::Function(_))
        && id_a == id_b
        && sem.only_binding(a) == Some(id_a)
        && binding.scope == sem.scope_id
        && sem.current_scope().get(a.id.as_str()) == Some(id_a)
        && EnclosingSuite::new(previous_siblings(&suite), stmt.into()).is_some()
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
    checker.semantic().match_builtin_expr(&call.func, "len")
        && ((matches!(call.func.as_ref(), Expr::Name(n) if n.id == "len")
            && is_unshadowed_builtin(checker, "len"))
            || checker.resolves_unambiguously_to_module(&call.func, "builtins"))
}
