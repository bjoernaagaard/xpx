use ruff_python_ast::{Expr, ExprCall, Operator, Stmt, UnaryOp};
use ruff_python_semantic::{BindingKind, Scope, ScopeKind};
use ruff_text_size::Ranged;

use super::{
    bound_parameter, contradicts_int, imported, is_builtin, is_int_call, range_bounds, range_iter,
    sole_binding,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{builtin_argument, is_integer_literal};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/int-math-sqrt",
    name: "int-math-sqrt",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use math.isqrt for the exact floor of an integer square root.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    let Some(arg @ (Expr::Call(_) | Expr::Name(_))) = sem
        .current_expression()
        .and_then(|expr| builtin_argument(checker, expr, "int"))
    else {
        return;
    };
    if !is_builtin(checker, &call.func, "int")
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.current_scopes().any(Scope::uses_star_imports)
    {
        return;
    }
    let Some(root) = square_root(checker, arg) else {
        return;
    };
    let ([value], []) = (&*root.arguments.args, &*root.arguments.keywords) else {
        return;
    };
    if sem.matches_qualified_name(&root.func, &["math", "sqrt"])
        && imported(checker, &root.func, "math")
        && integer_radicand(checker, value, call)
    {
        checker.report(
            &RULE,
            call.range(),
            "For a nonnegative integer input `n`, use `math.isqrt(n)` for the exact floor. Floating-point rounding can make `int(math.sqrt(n))` return the wrong integer.",
        );
    }
}

fn square_root<'a>(checker: &Checker<'a>, arg: &'a Expr) -> Option<&'a ExprCall> {
    if let Expr::Call(call) = arg {
        return Some(call);
    }
    let sem = checker.semantic();
    let binding = sem.binding(sole_binding(checker, arg)?);
    if binding.scope != sem.scope_id || !matches!(binding.kind, BindingKind::Assignment) {
        return None;
    }
    let (_, value) = super::assignment(binding.statement(sem)?)?;
    value.as_call_expr()
}

fn integer_radicand(checker: &Checker<'_>, expr: &Expr, call: &ExprCall) -> bool {
    if !expr.is_name_expr() {
        return integer_value(checker, expr);
    }
    let Some(id) = sole_binding(checker, expr) else {
        return false;
    };
    let sem = checker.semantic();
    let binding = sem.binding(id);
    match binding.kind {
        BindingKind::Argument => {
            let params = match sem.scopes[binding.scope].kind {
                ScopeKind::Function(func) => Some(func.parameters.as_ref()),
                ScopeKind::Lambda(lambda) => lambda.parameters.as_deref(),
                _ => None,
            };
            let Some(param) = params.and_then(|params| bound_parameter(params, binding)) else {
                return false;
            };
            if param
                .default()
                .is_some_and(|value| contradicts_radicand(checker, value))
            {
                return false;
            }
            match param.annotation() {
                Some(annotation) => is_builtin(checker, annotation, "int"),
                None => is_range_stop(checker, call),
            }
        }
        BindingKind::Assignment => {
            let declaration = match binding.statement(sem) {
                Some(Stmt::Assign(_)) => sem.scopes[binding.scope]
                    .shadowed_binding(id)
                    .and_then(|prev| sem.binding(prev).statement(sem)),
                stmt => stmt,
            };
            checker.all_assignments_match(expr, |value| match declaration {
                Some(Stmt::AnnAssign(ann)) => {
                    is_builtin(checker, &ann.annotation, "int")
                        && !contradicts_radicand(checker, value)
                }
                _ => integer_value(checker, value),
            })
        }
        BindingKind::LoopVar => {
            range_iter(checker, binding).is_some_and(|iter| range_bounds(checker, iter).is_some())
        }
        _ => false,
    }
}

fn contradicts_radicand(checker: &Checker<'_>, value: &Expr) -> bool {
    matches!(value, Expr::UnaryOp(op) if op.op == UnaryOp::USub && op.operand.is_number_literal_expr())
        || contradicts_int(checker, value)
}

fn integer_value(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return is_integer_literal(expr);
    };
    is_int_call(checker, call)
        || (matches!(&*call.arguments.args, [arg] if !arg.is_starred_expr())
            && call.arguments.keywords.is_empty()
            && is_builtin(checker, &call.func, "len"))
}

fn is_range_stop(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let mut parents = checker.semantic().current_expressions().skip(1);
    let (parent, bound) = match parents.next() {
        Some(Expr::BinOp(add))
            if add.op == Operator::Add
                && add.left.range() == call.range()
                && super::integer(&add.right, 1) =>
        {
            (parents.next(), add.range())
        }
        parent => (parent, call.range()),
    };
    parent
        .and_then(|expr| range_bounds(checker, expr))
        .is_some_and(|(stop, _)| stop.range() == bound)
}
