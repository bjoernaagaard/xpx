use ruff_python_ast::{Expr, ExprCall, Number, Stmt, UnaryOp};
use ruff_python_semantic::{BindingId, ScopeKind};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::current_suite;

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
    let (alias, mod_id) = super::numpy_member(checker, &call.func, func)?;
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
            if super::has_comment(checker, &kw.value)
                || checker.source().contains_line_break(kw.value.range())
            {
                return None;
            }
            format!(", offset={}", checker.slice(&kw.value))
        }
        None => String::new(),
    };
    let operand = checker.slice(op);
    has_asarray_origin(checker, call, mod_id)?;
    Some(format!(
        "On NumPy 2.0+, use `{alias}.linalg.{func}({operand}{tail})` for the last two axes."
    ))
}

fn has_asarray_origin(checker: &Checker<'_>, call: &ExprCall, mod_id: BindingId) -> Option<()> {
    let op = call.arguments.args[0].as_name_expr()?;
    let sem = checker.semantic();
    let stmt = sem.current_statement();
    if !matches!(sem.current_scope().kind, ScopeKind::Function(_)) || matches!(stmt, Stmt::While(_))
    {
        return None;
    }
    let id = sem.resolve_name(op)?;
    let binding = sem.binding(id);
    (sem.only_binding(op) == Some(id)
        && binding.scope == sem.scope_id
        && sem.current_scope().get(op.id.as_str()) == Some(id)
        && current_suite(checker)?.previous_sibling()?.range() == binding.statement(sem)?.range()
        && checker.all_assignments_match(&call.arguments.args[0], |rhs| {
            rhs.as_call_expr().is_some_and(|c| {
                matches!(c.arguments.args.as_ref(), [a] if !a.is_starred_expr())
                    && c.arguments.keywords.len() == 1
                    && super::numpy_member(checker, &c.func, "asarray")
                        .is_some_and(|(_, m)| m == mod_id)
                    && c.arguments
                        .find_keyword("dtype")
                        .and_then(|kw| super::numpy_member(checker, &kw.value, "float64"))
                        .is_some_and(|(_, m)| m == mod_id)
            })
        })
        && !binding.references().any(|ref_id| {
            let range = sem.reference(ref_id).range();
            stmt.range().contains_range(range) && range != op.range()
        }))
    .then_some(())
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
