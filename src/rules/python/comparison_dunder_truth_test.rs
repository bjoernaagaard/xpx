use ruff_python_ast::helpers::{ReturnStatementVisitor, is_docstring_stmt};
use ruff_python_ast::statement_visitor::StatementVisitor;
use ruff_python_ast::{
    self as ast, Expr, ExprAttribute, ExprCall, Stmt, StmtClassDef, StmtFunctionDef, UnaryOp,
};
use ruff_python_semantic::analyze::visibility;
use ruff_python_semantic::{BindingKind, ScopeId, SemanticModel, SemanticModelFlags};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/comparison-dunder-truth-test",
    name: "comparison-dunder-truth-test",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid testing a rich-comparison dunder call directly for truth when it can return NotImplemented.",
};

const NI: &str = "NotImplemented";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    let op = match attr.attr.as_str() {
        "__eq__" => "==",
        "__ne__" => "!=",
        "__lt__" => "<",
        "__le__" => "<=",
        "__gt__" => ">",
        "__ge__" => ">=",
        _ => return,
    };
    let (sem, Expr::Name(recv)) = (checker.semantic(), attr.value.as_ref()) else {
        return;
    };
    let mut s = sem.current_statements();
    let Some(Stmt::FunctionDef(func)) =
        s.find(|x| matches!(x, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
    else {
        return;
    };
    let (Some(Stmt::ClassDef(cls)), Some(scope)) =
        (s.next(), checker.scope_id_for_range(func.range()))
    else {
        return;
    };
    drop(s);
    if sem
        .flags
        .intersects(SemanticModelFlags::ANNOTATION | SemanticModelFlags::DEFERRED_TYPE_ALIAS)
        || func.name == attr.attr
        || is_non_instance(func, sem)
        || !sem.current_scope_ids().any(|id| id == scope)
        || !is_first_param(checker, func, scope, recv)
        || !is_truth_tested(checker, call)
        || returns_not_impl(checker, func)
        || !dunder_returns_not_impl(checker, cls, attr.attr.as_str())
    {
        return;
    }

    let tail = if !is_trivial_ne(func, attr, call) {
        format!("Write `self {op} other`, or test the result with `is NotImplemented` first.")
    } else if cls.arguments.as_deref().is_some_and(|a| {
        !a.args.is_empty()
            && !matches!(a.args.as_ref(), [o] if super::is_builtin(checker, o, "object"))
    }) {
        "Delete `__ne__` so Python derives it from `__eq__`, unless a base class overrides `__ne__` (in that case test the result with `is NotImplemented` first).".into()
    } else {
        "Delete `__ne__`; Python derives it from `__eq__`.".into()
    };
    let msg = format!(
        "`{}` can return NotImplemented, which raises TypeError on Python 3.14 when tested for truth. {tail}",
        attr.attr,
    );
    checker.report(&RULE, call.range(), msg);
}

fn is_non_instance(f: &StmtFunctionDef, sem: &SemanticModel<'_>) -> bool {
    visibility::is_overload(&f.decorator_list, sem)
        || visibility::is_staticmethod(&f.decorator_list, sem)
        || visibility::is_classmethod(&f.decorator_list, sem)
}

fn is_first_param(c: &Checker<'_>, f: &StmtFunctionDef, sid: ScopeId, r: &ast::ExprName) -> bool {
    let (sem, p) = (c.semantic(), &f.parameters);
    let Some(param) = p.posonlyargs.first().or_else(|| p.args.first()) else {
        return false;
    };
    let (name, scope) = (param.name().as_str(), &sem.scopes[sid]);
    r.id == name
        && scope.get(name).is_some_and(|bid| {
            sem.resolve_name(r) == Some(bid)
                && matches!(sem.binding(bid).kind, BindingKind::Argument)
                && scope.shadowed_binding(bid).is_none()
                && sem.rebinding_scopes(bid).is_none()
                && !c.externally_rebound(sid, name)
        })
}

fn is_truth_tested(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let mut child = call.range();
    let in_ifs =
        |gs: &[ast::Comprehension], c| gs.iter().any(|g| g.ifs.iter().any(|i| i.range() == c));
    for parent in checker.semantic().current_expressions().skip(1) {
        match parent {
            Expr::UnaryOp(u) if u.op == UnaryOp::Not => return true,
            Expr::BoolOp(b) if b.values.last().is_some_and(|v| v.range() == child) => {
                child = b.range();
            }
            Expr::BoolOp(_) => return true,
            Expr::If(e) if e.test.range() == child => return true,
            Expr::If(e) => child = e.range(),
            Expr::Named(n) if n.value.range() == child => child = n.range(),
            Expr::Call(o) => {
                return matches!(o.arguments.args.as_ref(), [a] if a.range() == child && !a.is_starred_expr())
                    && o.arguments.keywords.is_empty()
                    && super::is_builtin(checker, &o.func, "bool");
            }
            Expr::ListComp(c) => return in_ifs(&c.generators, child),
            Expr::SetComp(c) => return in_ifs(&c.generators, child),
            Expr::DictComp(c) => return in_ifs(&c.generators, child),
            Expr::Generator(c) => return in_ifs(&c.generators, child),
            _ => return false,
        }
    }
    match checker.semantic().current_statement() {
        Stmt::If(s) => {
            s.test.range() == child
                || s.elif_else_clauses
                    .iter()
                    .any(|c| c.test.as_ref().is_some_and(|t| t.range() == child))
        }
        Stmt::While(ast::StmtWhile { test, .. }) | Stmt::Assert(ast::StmtAssert { test, .. }) => {
            test.range() == child
        }
        Stmt::Match(s) => s
            .cases
            .iter()
            .any(|c| c.guard.as_ref().is_some_and(|g| g.range() == child)),
        _ => false,
    }
}

fn dunder_returns_not_impl(c: &Checker<'_>, cls: &StmtClassDef, dunder: &str) -> bool {
    let sem = c.semantic();
    for stmt in cls.body.iter().rev() {
        match stmt {
            Stmt::FunctionDef(f)
                if f.name.as_str() == dunder
                    && !visibility::is_overload(&f.decorator_list, sem) =>
            {
                return !f.is_async && !is_non_instance(f, sem) && returns_not_impl(c, f);
            }
            Stmt::Assign(ast::StmtAssign { targets, .. })
            | Stmt::Delete(ast::StmtDelete { targets, .. })
                if targets
                    .iter()
                    .any(|t| matches!(t, Expr::Name(n) if n.id == dunder)) =>
            {
                return false;
            }
            _ => {}
        }
    }
    false
}

fn returns_not_impl(c: &Checker<'_>, f: &StmtFunctionDef) -> bool {
    let Some(sid) = c.scope_id_for_range(f.range()) else {
        return false;
    };
    let mut v = ReturnStatementVisitor::default();
    v.visit_body(&f.body);
    !f.type_params
        .as_deref()
        .is_some_and(|tp| tp.type_params.iter().any(|p| p.name() == NI))
        && v.returns
            .iter()
            .any(|r| r.value.as_deref().is_some_and(|e| is_not_impl(c, sid, e)))
}

fn is_not_impl(c: &Checker<'_>, sid: ScopeId, e: &Expr) -> bool {
    let sem = c.semantic();
    match e {
        Expr::If(x) => is_not_impl(c, sid, &x.body) || is_not_impl(c, sid, &x.orelse),
        Expr::Named(n) => is_not_impl(c, sid, &n.value),
        _ => sem
            .resolve_qualified_name(e)
            .is_some_and(|qn| match qn.segments() {
                ["", NI] => {
                    sem.has_builtin_binding_in_scope(NI, sid)
                        && !c.is_shadowed_by_type_param_in_scope(NI, None, sid, None)
                        && !sem.scopes.ancestors(sid).any(|s| {
                            s.uses_star_imports()
                                || (!s.kind.is_class()
                                    && s.get_all(NI).any(|b| !sem.binding(b).kind.is_builtin()))
                        })
                        && !c.externally_rebound(ScopeId::global(), NI)
                }
                ["builtins", NI] => c.with_eval_scope(sid, || super::imported(c, e, "builtins")),
                _ => false,
            }),
    }
}

fn is_trivial_ne(func: &StmtFunctionDef, attr: &ExprAttribute, call: &ExprCall) -> bool {
    let params = &func.parameters;
    let body = match func.body.as_slice() {
        [doc, rest @ ..] if is_docstring_stmt(doc) => rest,
        body => body,
    };
    let mut pos = params.posonlyargs.iter().chain(&params.args);
    !func.is_async
        && func.name.as_str() == "__ne__"
        && attr.attr.as_str() == "__eq__"
        && func.decorator_list.is_empty()
        && params.len() == 2
        && params.posonlyargs.len() + params.args.len() == 2
        && matches!((pos.next(), pos.next()), (Some(first), Some(second))
            if first.default.is_none() && second.default.is_none()
                && call.arguments.keywords.is_empty()
                && matches!(call.arguments.args.as_ref(), [Expr::Name(arg)] if arg.id == second.name().as_str()))
        && matches!(body, [Stmt::Return(ret)]
            if matches!(ret.value.as_deref(), Some(Expr::UnaryOp(unary)) if unary.op == UnaryOp::Not && unary.operand.range() == call.range()))
}
