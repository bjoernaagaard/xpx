//! Replace a single-line list comprehension that repeats one reference with list multiplication.

use ruff_diagnostics::Fix;
use ruff_python_ast::traversal::EnclosingSuite;
use ruff_python_ast::{Expr, ExprListComp, ExprName, Stmt, StmtFunctionDef};
use ruff_python_semantic::{BindingKind as BK, Scope, ScopeId, ScopeKind, SemanticModel};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{expression_edit, has_comment};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::int_value;

pub static RULE: RuleMeta = RuleMeta {
    id: "optimize/repeated-list-element",
    name: "repeated-list-element",
    pack: Pack::Optimize,
    severity: Severity::Info,
    fix_safety: FixSafety::Safe,
    summary: "Replace a comprehension that repeats one reference with list repetition.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    let _ = try_check(checker, stmt);
}

fn try_check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) -> Option<()> {
    let (comp, iter, target) = candidate_comp(stmt)?;
    if !checker.is_rule_enabled(&RULE) || checker.source().contains_line_break(comp.range()) {
        return None;
    }
    let ScopeKind::Function(func) = checker.semantic().current_scope().kind else {
        return None;
    };
    let (count, is_placeholder) = repeat_count(checker, iter, &comp.elt)?;
    if let Expr::Name(elt) = comp.elt.as_ref()
        && !is_stable_local(checker, func, stmt, target.id.as_str(), elt)
    {
        return None;
    }
    let (elt_src, count_src) = (checker.slice(comp.elt.as_ref()), checker.slice(count));
    let replacement = format!("[{elt_src}] * {count_src}");
    let message = if is_placeholder {
        format!("Use `{replacement}` to make one placeholder per row.")
    } else {
        format!("This comprehension repeats the same reference. Use `{replacement}`.")
    };
    let fix = (!has_comment(checker, comp.range()))
        .then(|| Fix::safe_edit(expression_edit(checker, comp.range(), replacement)));
    checker.report_full(&RULE, RULE.severity, comp.range(), message, fix);
    Some(())
}

fn candidate_comp(stmt: &Stmt) -> Option<(&ExprListComp, &Expr, &ExprName)> {
    let rhs = match stmt {
        Stmt::Return(r) => r.value.as_deref()?,
        Stmt::Assign(a) if matches!(a.targets.as_slice(), [Expr::Name(_) | Expr::Attribute(_)]) => {
            &a.value
        }
        Stmt::AnnAssign(a) if matches!(a.target.as_ref(), Expr::Name(_) | Expr::Attribute(_)) => {
            a.value.as_deref()?
        }
        _ => return None,
    };
    let comp = rhs.as_list_comp_expr()?;
    match (comp.generators.as_slice(), comp.elt.as_ref()) {
        ([g], Expr::NoneLiteral(_) | Expr::Name(_)) if !g.is_async && g.ifs.is_empty() => {
            Some((comp, &g.iter, g.target.as_name_expr()?))
        }
        _ => None,
    }
}

fn repeat_count<'a>(checker: &Checker<'_>, iter: &'a Expr, elt: &Expr) -> Option<(&'a Expr, bool)> {
    let arg = single_builtin_arg(checker, iter, "range")?;
    if let Some(value) = int_value(arg) {
        return (2..=i64::from(i32::MAX))
            .contains(&value)
            .then_some((arg, false));
    }
    let rows = elt
        .is_none_literal_expr()
        .then(|| single_builtin_arg(checker, arg, "len")?.as_name_expr())
        .flatten()?;
    let sem = checker.semantic();
    let b = sem.binding(sem.resolve_name(rows)?);
    (!(b.kind.is_builtin()
        || matches!(
            b.kind,
            BK::Annotation | BK::Deletion | BK::Global(None) | BK::UnboundException(_)
        )
        || has_class_private_collision(sem, rows.id.as_str())
        || checker.is_shadowed_by_active_type_param(rows.id.as_str(), Some(b.scope))
        || (b.scope != sem.scope_id && sem.current_scope().has(rows.id.as_str()))))
    .then_some((arg, true))
}

fn has_class_private_collision(sem: &SemanticModel<'_>, name: &str) -> bool {
    name.starts_with('_') && name.contains("__") && sem.current_scopes().any(|s| s.kind.is_class())
}

fn single_builtin_arg<'a>(checker: &Checker<'_>, expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let sem = checker.semantic();
    let [arg] = call.arguments.args.as_ref() else {
        return None;
    };
    (call.arguments.keywords.is_empty()
        && matches!(call.func.as_ref(), Expr::Name(id) if id.id.as_str() == name)
        && sem.match_builtin_expr(&call.func, name)
        && sem.has_builtin_binding(name)
        && !checker.is_shadowed_by_active_type_param(name, None)
        && !sem.current_scopes().any(Scope::uses_star_imports)
        && !sem
            .current_scopes()
            .filter(|s| !s.kind.is_class())
            .flat_map(|s| s.get_all(name))
            .any(|bid| !sem.binding(bid).kind.is_builtin())
        && !checker.externally_rebound(ScopeId::global(), name))
    .then_some(arg)
}

fn is_stable_local(
    checker: &Checker<'_>,
    func: &StmtFunctionDef,
    stmt: &Stmt,
    target: &str,
    elt: &ExprName,
) -> bool {
    let sem = checker.semantic();
    sem.resolve_name(elt).is_some_and(|elt_bid| {
        let binding = sem.binding(elt_bid);
        let mut bindings = sem
            .current_scope()
            .get_all(elt.id.as_str())
            .filter(|&id| !matches!(sem.binding(id).kind, BK::Annotation));
        if binding.scope != sem.scope_id
            || elt.id == target
            || has_class_private_collision(sem, elt.id.as_str())
            || checker.externally_rebound(sem.scope_id, elt.id.as_str())
            || sem.rebinding_scopes(elt_bid).is_some()
            || bindings.next() != Some(elt_bid)
            || bindings.next().is_some()
        {
            return false;
        }
        match binding.kind {
            BK::Argument => true,
            BK::Assignment => binding.statement(sem).is_some_and(|s| {
                let lhs = match s {
                    Stmt::Assign(a) if a.targets.len() == 1 => Some(&a.targets[0]),
                    Stmt::AnnAssign(a) if a.value.is_some() => Some(a.target.as_ref()),
                    _ => None,
                };
                s.end() < stmt.start()
                    && EnclosingSuite::new(&func.body, s.into()).is_some()
                    && matches!(lhs, Some(Expr::Name(t)) if t.id == elt.id)
            }),
            _ => false,
        }
    })
}
