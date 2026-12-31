//! Return `sorted(...)` directly instead of building, sorting and returning a temporary list.

use ruff_python_ast::helpers::{any_over_body, any_over_expr, is_docstring_stmt, map_callable};
use ruff_python_ast::{Expr, ExprContext, ExprName, Stmt, StmtFunctionDef, StmtReturn};
use ruff_python_semantic::{BindingKind, ScopeKind};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

use super::{has_class_private_collision, is_unshadowed_builtin};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, previous_siblings};
use crate::{checker::Checker, edits::has_comment};

pub static RULE: RuleMeta = RuleMeta {
    id: "optimize/list-then-sort",
    name: "list-then-sort",
    pack: Pack::Optimize,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Return `sorted(...)` directly instead of building, sorting and returning a temporary list.",
};

pub fn check<'a>(checker: &mut Checker<'a>, ret: &'a StmtReturn) {
    let _ = try_check(checker, ret);
}

fn try_check<'a>(ck: &mut Checker<'a>, ret: &'a StmtReturn) -> Option<()> {
    let returned = ret.value.as_deref()?.as_name_expr()?;
    let sem = ck.semantic();
    let suite = ck.is_rule_enabled(&RULE).then(|| current_suite(ck))??;
    let (ScopeKind::Function(func), Some(Stmt::FunctionDef(par)), [prefix @ .., asgn, srt]) = (
        sem.current_scope().kind,
        sem.current_statement_parent(),
        previous_siblings(&suite),
    ) else {
        return None;
    };
    let assign = asgn.as_assign_stmt()?;
    let lc = assign.value.as_call_expr()?;
    let sc = srt.as_expr_stmt()?.value.as_call_expr()?;
    let (attr, la, sa) = (sc.func.as_attribute_expr()?, &lc.arguments, &sc.arguments);
    let ([Expr::Name(tgt)], [arg], []) = (assign.targets.as_slice(), &*la.args, &*la.keywords)
    else {
        return None;
    };
    let rev = match (attr.attr.as_str(), &*sa.args, &*sa.keywords) {
        ("sort", [], []) => None,
        ("sort", [], [kw]) if kw.arg.as_deref() == Some("reverse") => {
            Some(kw.value.as_boolean_literal_expr()?.value)
        }
        _ => return None,
    };
    let recv = attr.value.as_name_expr()?;
    let ok_fn = matches!(lc.func.as_ref(), Expr::Name(id) if id.id == "list")
        && sem.match_builtin_expr(&lc.func, "list");
    let kind_ok = matches!(arg, Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_));
    let clean = !ck.source().contains_line_break(arg.range()) && !has_comment(ck, arg.range());
    let ok_arg = kind_ok && clean && !any_over_expr(arg, Expr::is_named_expr);
    let in_cls = sem
        .current_scopes()
        .nth(1)
        .is_some_and(|s| s.kind.is_class());
    let bare_dec = func.decorator_list.iter().all(|d| {
        matches!(
            ck.slice(map_callable(&d.expression)),
            "deprecated" | "warnings.deprecated" | "typing_extensions.deprecated"
        )
    });
    let bare = rev.is_none() && bare_dec && !in_cls && prefix.iter().all(is_docstring_stmt);
    let fwd = bare && matches!(arg, Expr::Name(nm) if func.parameters.includes(&nm.id));
    let ok_ctx = par.range() == func.range() && suite.next_siblings().is_empty() && !fwd;
    let ok_id = tgt.id == returned.id && recv.id == tgt.id && ok_fn && ok_arg;
    let ok_bi = is_unshadowed_builtin(ck, "list") && is_unshadowed_builtin(ck, "sorted");
    if !(ok_ctx && ok_id && ok_bi) {
        return None;
    }
    exclusive(ck, func, asgn.range(), [tgt, recv, returned])?;
    let kw = ["", ", reverse=False", ", reverse=True"][rev.map_or(0, |flag| usize::from(flag) + 1)];
    let tail = "directly instead of building, sorting and returning a temporary list.";
    let msg = format!("Return `sorted({}{kw})` {tail}", ck.slice(arg));
    ck.report(&RULE, sc.range(), msg);
    Some(())
}

fn exclusive(ck: &Checker<'_>, f: &StmtFunctionDef, a: TextRange, n: [&ExprName; 3]) -> Option<()> {
    let sem = ck.semantic();
    let (sid, name) = (sem.scope_id, n[0].id.as_str());
    let mut bs = sem.current_scope().get_all(name);
    let bid = bs.next().filter(|_| bs.next().is_none())?;
    let (bind, ok) = (sem.binding(bid), [n[1].range(), n[2].range()]);
    let mut rs = bind.references().map(|id| sem.reference(id));
    let (r1, r2) = (rs.next()?, rs.next()?);
    let ok_b = (bind.scope, bind.range(), sem.rebinding_scopes(bid)) == (sid, n[0].range(), None);
    let ok_k = matches!(bind.kind, BindingKind::Assignment) && rs.next().is_none();
    let ok_u = (sem.only_binding(n[1]), sem.only_binding(n[2])) == (Some(bid), Some(bid));
    let ok_r = (r1.scope_id(), r2.scope_id(), r1.is_load(), r2.is_load()) == (sid, sid, true, true);
    let ok_rng = [r1.range(), r2.range()] == ok || [r2.range(), r1.range()] == ok;
    let ok_s = bind.statement(sem).map(Ranged::range) == Some(a);
    let ok_x = !has_class_private_collision(sem, name) && !ck.externally_rebound(sid, name);
    if !(ok_b && ok_k && ok_u && ok_r && ok_rng && ok_s && ok_x) {
        return None;
    }
    let anc = |id| {
        sem.scopes
            .ancestor_ids(sid)
            .any(|s| s == sem.binding(id).scope)
    };
    let is_f = |id: &str| {
        matches!(
            id,
            "locals" | "vars" | "eval" | "exec" | "currentframe" | "_getframe"
        )
    };
    let q_hit = |expr: &Expr| {
        sem.resolve_qualified_name(expr).is_some_and(|qn| {
            matches!(
                qn.segments(),
                ["inspect", "currentframe"]
                    | ["sys", "_getframe"]
                    | ["builtins", "locals" | "vars" | "eval" | "exec"]
            )
        })
    };
    let nested_arg = |id| !anc(id) && matches!(sem.binding(id).kind, BindingKind::Argument);
    (!any_over_body(&f.body, |expr| match expr {
        Expr::Name(nm) if matches!(nm.ctx, ExprContext::Load) => {
            let res = sem.resolve_name(nm);
            let ex = nm.id == name && !ok.contains(&nm.range()) && res.is_none_or(anc);
            (is_f(&nm.id) && !res.is_some_and(nested_arg)) || q_hit(expr) || ex
        }
        Expr::Attribute(attr) => is_f(&attr.attr) || attr.attr.as_str() == "f_locals",
        _ => false,
    }))
    .then_some(())
}
