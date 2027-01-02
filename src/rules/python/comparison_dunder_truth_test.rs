use ruff_python_ast::{
    self as ast, Expr, ExprAttribute, ExprCall, Stmt, StmtClassDef, StmtFunctionDef, UnaryOp,
    helpers::is_docstring_stmt,
    visitor::{self, Visitor},
};
use ruff_python_semantic::{
    BindingKind, ScopeId, ScopeKind, SemanticModelFlags as Flags, analyze::visibility,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::is_unconditional_in_scope as uncond;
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
const ERR: &str =
    "can return NotImplemented, which raises TypeError on Python 3.14 when tested for truth.";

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
    let f = s.find(|x| matches!(x, Stmt::FunctionDef(_) | Stmt::ClassDef(_)));
    let (Some(Stmt::FunctionDef(func)), Some(Stmt::ClassDef(cls))) = (f, s.next()) else {
        return;
    };
    drop(s);
    let Some(scope) = checker.scope_id_for_range(func.range()) else {
        return;
    };
    if sem
        .flags
        .intersects(Flags::ANNOTATION | Flags::DEFERRED_TYPE_ALIAS)
        || func.name == attr.attr
        || visibility::is_overload(&func.decorator_list, sem)
        || visibility::is_staticmethod(&func.decorator_list, sem)
        || visibility::is_classmethod(&func.decorator_list, sem)
        || !sem.current_scope_ids().any(|id| id == scope)
        || !is_first_param(checker, func, scope, recv)
        || !is_truth_tested(checker, call)
        || scan_returns_ni(checker, func, false)
        || !dunder_returns_ni(checker, cls, attr.attr.as_str())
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
    checker.report(&RULE, call.range(), format!("`{}` {ERR} {tail}", attr.attr));
}

fn is_first_param(c: &Checker<'_>, f: &StmtFunctionDef, sid: ScopeId, r: &ast::ExprName) -> bool {
    let p = &f.parameters;
    let Some(param) = p.posonlyargs.first().or(p.args.first()) else {
        return false;
    };
    let (sem, name) = (c.semantic(), param.name().as_str());
    let scope = &sem.scopes[sid];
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
    let has = |e: Option<&Expr>| e.is_some_and(|x| x.range() == child);
    match checker.semantic().current_statement() {
        Stmt::If(s) => {
            s.test.range() == child || s.elif_else_clauses.iter().any(|c| has(c.test.as_ref()))
        }
        Stmt::While(s) => s.test.range() == child,
        Stmt::Assert(s) => s.test.range() == child,
        Stmt::Match(s) => s.cases.iter().any(|c| has(c.guard.as_deref())),
        _ => false,
    }
}

fn dunder_returns_ni<'a>(c: &Checker<'a>, cls: &'a StmtClassDef, dunder: &str) -> bool {
    let (sem, Some(cs)) = (c.semantic(), c.scope_id_for_range(cls.range())) else {
        return false;
    };
    for bid in sem.scopes[cs].get_all(dunder) {
        let b = sem.binding(bid);
        let f = match b.kind {
            BindingKind::Annotation => continue,
            BindingKind::FunctionDefinition(s) => match sem.scopes[s].kind {
                ScopeKind::Function(f) if visibility::is_overload(&f.decorator_list, sem) => {
                    continue;
                }
                ScopeKind::Function(f) => f,
                _ => return false,
            },
            _ => return false,
        };
        return b.statement(sem).is_some_and(|st| uncond(c, cs, st))
            && !f.is_async
            && !visibility::is_staticmethod(&f.decorator_list, sem)
            && !visibility::is_classmethod(&f.decorator_list, sem)
            && scan_returns_ni(c, f, true);
    }
    false
}

struct BodyScan<'a, 'b>(&'b Checker<'a>, ScopeId, bool, bool);

impl<'a> Visitor<'a> for BodyScan<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::FunctionDef(_) | Stmt::ClassDef(_) | Stmt::TypeAlias(_) = stmt {
            return;
        }
        if let Stmt::Return(ast::StmtReturn { value: Some(e), .. }) = stmt {
            self.3 |= ni_expr(self.0, self.1, e);
        }
        visitor::walk_stmt(self, stmt);
    }
    fn visit_annotation(&mut self, _: &'a Expr) {}
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Yield(_) | Expr::YieldFrom(_) => self.2 = true,
            Expr::Lambda(l) => l.parameters.iter().for_each(|p| self.visit_parameters(p)),
            _ => visitor::walk_expr(self, expr),
        }
    }
}

fn scan_returns_ni<'a>(c: &Checker<'a>, f: &'a StmtFunctionDef, reject_yield: bool) -> bool {
    let Some(sid) = c.scope_id_for_range(f.range()) else {
        return false;
    };
    let mut s = BodyScan(c, sid, false, false);
    s.visit_body(&f.body);
    let tp = f.type_params.as_deref();
    s.3 && !(reject_yield && s.2)
        && !tp.is_some_and(|t| t.type_params.iter().any(|p| p.name() == NI))
}

fn ni_expr(c: &Checker<'_>, sid: ScopeId, e: &Expr) -> bool {
    let sem = c.semantic();
    match e {
        Expr::If(x) => ni_expr(c, sid, &x.body) || ni_expr(c, sid, &x.orelse),
        Expr::Named(n) => ni_expr(c, sid, &n.value),
        _ => sem
            .resolve_qualified_name(e)
            .is_some_and(|qn| match qn.segments() {
                ["", NI] => {
                    sem.has_builtin_binding_in_scope(NI, sid)
                        && !c.is_shadowed_by_type_param_in_scope(NI, None, sid, None)
                        && !c.externally_rebound(ScopeId::global(), NI)
                        && !sem.scopes.ancestors(sid).any(|s| {
                            s.uses_star_imports()
                                || (!s.kind.is_class()
                                    && s.get_all(NI).any(|b| !sem.binding(b).kind.is_builtin()))
                        })
                }
                ["builtins", NI] => c.with_eval_scope(sid, || super::imported(c, e, "builtins")),
                _ => false,
            }),
    }
}

fn is_trivial_ne(func: &StmtFunctionDef, attr: &ExprAttribute, call: &ExprCall) -> bool {
    let ret = match func.body.as_slice() {
        [doc, Stmt::Return(r)] if is_docstring_stmt(doc) => r,
        [Stmt::Return(r)] => r,
        _ => return false,
    };
    let params = &func.parameters;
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
        && matches!(ret.value.as_deref(), Some(Expr::UnaryOp(u)) if u.op == UnaryOp::Not && u.operand.range() == call.range())
}
