use ruff_python_ast::helpers::{any_over_expr, any_over_stmt};
use ruff_python_ast::{Expr, ExprCall, Number, Stmt, UnaryOp};
use ruff_python_semantic::{BindingId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, previous_siblings};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/linalg-matrix-diagonal-trace",
    name: "linalg-matrix-diagonal-trace",
    pack: Pack::Numpy,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Use np.linalg.diagonal or np.linalg.trace for the last two axes on NumPy 2.0+.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, func: &str) {
    if !super::in_numpy_compat_context(checker)
        && let Some(msg) = match_call(checker, call, func)
    {
        checker.report(&RULE, call.range(), msg);
    }
}

fn match_call(checker: &Checker<'_>, call: &ExprCall, func: &str) -> Option<String> {
    let (alias, mod_id) = np_member(checker, &call.func, func)?;
    let args = &call.arguments;
    let [Expr::Name(op)] = args.args.as_ref() else {
        return None;
    };
    let offset_kw = args.find_keyword("offset");
    let kw_int = |n| args.find_keyword(n).and_then(|k| small_int(&k.value));
    if args.keywords.len() != usize::from(offset_kw.is_some()) + 2
        || kw_int("axis1") != Some(-2)
        || kw_int("axis2") != Some(-1)
    {
        return None;
    }
    let tail = match offset_kw {
        Some(kw) => {
            small_int(&kw.value)?;
            let text = checker.slice(&kw.value);
            if super::has_comment(checker, &kw.value) || text.contains(['\n', '\r']) {
                return None;
            }
            format!(", offset={text}")
        }
        None => String::new(),
    };
    let operand = checker.slice(op);
    if super::has_comment(checker, op) || operand.contains(['\n', '\r']) {
        return None;
    }
    has_asarray_origin(checker, call, mod_id)?;
    Some(format!(
        "On NumPy 2.0+, use `{alias}.linalg.{func}({operand}{tail})` for the last two axes."
    ))
}

fn has_asarray_origin(checker: &Checker<'_>, call: &ExprCall, mod_id: BindingId) -> Option<()> {
    let op = call.arguments.args[0].as_name_expr()?;
    let sem = checker.semantic();
    let id = sem.resolve_name(op)?;
    let binding = sem.binding(id);
    let mut all = sem.current_scope().get_all(op.id.as_str());
    let suite = current_suite(checker)?;
    let uses = |e: &Expr| {
        e.as_name_expr()
            .is_some_and(|n| sem.resolve_name(n) == Some(id))
    };
    let stmt = sem.current_statement();
    let earlier_use = matches!(stmt, Stmt::While(_))
        || any_over_stmt(stmt, |e| e.start() < call.start() && uses(e))
        || sem.current_expressions().any(|e| {
            matches!(e, Expr::If(i) if !i.test.range().contains_range(call.range()) && any_over_expr(&i.test, uses))
        });
    (matches!(sem.current_scope().kind, ScopeKind::Function(_))
        && sem.only_binding(op) == Some(id)
        && binding.scope == sem.scope_id
        && all.next() == Some(id)
        && all.next().is_none()
        && previous_siblings(&suite).last()?.range() == binding.statement(sem)?.range()
        && !earlier_use
        && checker.all_assignments_match(&call.arguments.args[0], |rhs| {
            rhs.as_call_expr().is_some_and(|c| {
                matches!(c.arguments.args.as_ref(), [a] if !a.is_starred_expr())
                    && c.arguments.keywords.len() == 1
                    && np_member(checker, &c.func, "asarray").is_some_and(|(_, m)| m == mod_id)
                    && c.arguments
                        .find_keyword("dtype")
                        .and_then(|kw| np_member(checker, &kw.value, "float64"))
                        .is_some_and(|(_, m)| m == mod_id)
            })
        }))
    .then_some(())
}

fn np_member<'a>(checker: &Checker<'a>, expr: &Expr, name: &str) -> Option<(&'a str, BindingId)> {
    let attr = super::numpy_attr(checker, expr)?;
    let module = attr.value.as_name_expr()?;
    let sem = checker.semantic();
    let id = sem.resolve_name(module)?;
    let alias = checker.slice(module);
    (attr.attr.as_str() == name
        && !sem.scopes[sem.binding(id).scope].kind.is_class()
        && checker.resolves_unambiguously_to_module(expr, "numpy")
        && sem.matches_qualified_name(expr, &["numpy", name])
        && !super::has_comment(checker, module)
        && !alias.contains(['\n', '\r']))
    .then_some((alias, id))
}

fn small_int(expr: &Expr) -> Option<i16> {
    let (neg, n) = match expr {
        Expr::NumberLiteral(n) => (false, n),
        Expr::UnaryOp(u) if u.op == UnaryOp::USub => (true, u.operand.as_number_literal_expr()?),
        _ => return None,
    };
    let Number::Int(v) = &n.value else {
        return None;
    };
    i16::try_from(v.as_u16()?)
        .ok()
        .map(|m| if neg { -m } else { m })
}
