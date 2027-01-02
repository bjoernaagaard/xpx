use ruff_python_ast::{ExceptHandler, Expr, ExprAttribute, ExprCall, Stmt};
use ruff_python_semantic::{
    BindingKind, GeneratorKind, Imported, ResolvedReference, Scope, ScopeId, ScopeKind,
    SemanticModel,
};
use ruff_text_size::{Ranged, TextRange, TextSize};

use super::{imported, is_builtin};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/counter-fromkeys",
    name: "counter-fromkeys",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Counter.fromkeys() raises NotImplementedError; pass an iterable to count or seed via dict.fromkeys().",
};

const MESSAGE: &str = "Counter.fromkeys() raises NotImplementedError. To seed counts, use Counter(dict.fromkeys(keys, 0)); to count occurrences, pass the iterable instead.";
const MAX_REPLACEMENT_REFS: usize = 256;

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let args = &call.arguments;
    if !args.keywords.is_empty()
        || !matches!(args.args.len(), 1 | 2)
        || args.args.iter().any(Expr::is_starred_expr)
    {
        return;
    }
    let sem = checker.semantic();
    if sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.current_scopes().any(Scope::uses_star_imports)
        || !sem.matches_qualified_name(&attr.value, &["collections", "Counter"])
        || !imported(checker, &attr.value, "collections")
        || counter_fromkeys_replaced(sem, call.start())
        || is_not_implemented_error_handled(checker, call.range())
    {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}

fn counter_fromkeys_replaced(sem: &SemanticModel<'_>, call_start: TextSize) -> bool {
    let call_owner = eager_owner(sem, sem.scope_id);
    let mut checked = 0;
    // A write outlives the import name, including aliases local to eager class bodies.
    for binding in sem.bindings.iter() {
        let Some(import) = binding.as_any_import() else {
            continue;
        };
        let chain: &[&str] = match import.qualified_name().segments() {
            ["collections", "Counter"] => &["fromkeys"],
            ["collections", ..]
                if matches!(
                    binding.kind,
                    BindingKind::Import(_) | BindingKind::SubmoduleImport(_)
                ) =>
            {
                &["Counter", "fromkeys"]
            }
            _ => continue,
        };
        let owner = eager_owner(sem, binding.scope);
        if !sem.scopes.ancestor_ids(sem.scope_id).any(|s| s == owner) {
            continue;
        }
        checked += binding.references.len();
        if checked > MAX_REPLACEMENT_REFS
            || binding.references().any(|id| {
                let reference = sem.reference(id);
                let owner = eager_owner(sem, reference.scope_id());
                let visible = (owner == ScopeId::global() && call_owner != ScopeId::global())
                    || (reference.start() < call_start
                        && sem.scopes.ancestor_ids(sem.scope_id).any(|s| s == owner));
                visible && replaces_chain(sem, reference, chain)
            })
        {
            return true;
        }
    }
    false
}

fn eager_owner(sem: &SemanticModel<'_>, scope_id: ScopeId) -> ScopeId {
    sem.scopes
        .ancestor_ids(scope_id)
        .find(|&sid| match sem.scopes[sid].kind {
            ScopeKind::Class(_) => false,
            ScopeKind::Generator { kind, .. } => kind == GeneratorKind::Generator,
            _ => true,
        })
        .unwrap_or(ScopeId::global())
}

fn replaces_chain(sem: &SemanticModel<'_>, r: &ResolvedReference, chain: &[&str]) -> bool {
    let Some(node) = r.expression_id() else {
        return false;
    };
    let (mut parents, mut prev) = (sem.expressions(node).skip(1), r.range());
    for &attr in chain {
        match parents.next() {
            Some(Expr::Attribute(a)) if a.value.range() == prev && a.attr.as_str() == attr => {
                if !a.ctx.is_load() {
                    return true;
                }
                prev = a.range();
            }
            Some(Expr::Call(c)) => {
                let args = &c.arguments.args;
                let builtin = sem.resolve_builtin_symbol(&c.func);
                return args.first().is_some_and(|a| a.range() == prev)
                    && matches!(builtin, Some("setattr" | "delattr"))
                    && !matches!(args.get(1), Some(Expr::StringLiteral(k)) if k.value.to_str() != attr);
            }
            _ => return false,
        }
    }
    false
}

fn is_not_implemented_error_handled(checker: &Checker<'_>, range: TextRange) -> bool {
    let sem = checker.semantic();
    let mut exprs = sem.current_expressions().skip(1).peekable();
    while let Some(expr) = exprs.next() {
        match expr {
            Expr::Lambda(lam) if lam.body.range().contains_range(range) => {
                match exprs.peek().copied() {
                    Some(Expr::Call(c)) if c.func.range() == lam.range() => {}
                    Some(Expr::Call(c)) if handles_nie_call(checker, c, Some(lam.range())) => {
                        return true;
                    }
                    _ => return false,
                }
            }
            Expr::Generator(g)
                if !g
                    .generators
                    .first()
                    .is_some_and(|f| f.iter.range().contains_range(range)) =>
            {
                // A surrounding handler can catch iteration during unpacking, a
                // comprehension or a consumer call, but not a stored generator.
                let stored = match exprs.peek() {
                    None => match sem.current_statement() {
                        Stmt::Assign(a) => a
                            .targets
                            .iter()
                            .all(|t| !matches!(t, Expr::Tuple(_) | Expr::List(_))),
                        Stmt::AnnAssign(_) | Stmt::Return(_) => true,
                        _ => false,
                    },
                    Some(parent) => matches!(parent, Expr::Named(_) | Expr::Yield(_)),
                };
                if stored {
                    return false;
                }
            }
            _ => {}
        }
    }
    in_not_implemented_handler(checker, range)
}

fn in_not_implemented_handler(checker: &Checker<'_>, range: TextRange) -> bool {
    let in_suite = |s: &[Stmt]| {
        s.first()
            .zip(s.last())
            .is_some_and(|(a, b)| a.start() <= range.start() && range.end() <= b.end())
    };
    for stmt in checker.semantic().current_statements() {
        match stmt {
            Stmt::FunctionDef(f) if f.body.first().is_some_and(|s| s.start() <= range.start()) => {
                return false;
            }
            Stmt::Try(t)
                if in_suite(&t.body)
                    && t.handlers.iter().any(|ExceptHandler::ExceptHandler(h)| {
                        h.type_
                            .as_deref()
                            .is_some_and(|ty| catches_nie(checker, ty))
                    }) =>
            {
                return true;
            }
            Stmt::With(w) if !w.is_async => {
                let in_body = in_suite(&w.body);
                if w.items.iter().any(|i| {
                    (in_body || i.context_expr.end() < range.start())
                        && i.context_expr
                            .as_call_expr()
                            .is_some_and(|c| handles_nie_call(checker, c, None))
                }) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn catches_nie(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::Tuple(t) => t.elts.iter().any(|e| catches_nie(checker, e)),
        _ => is_builtin(checker, expr, "NotImplementedError"),
    }
}

fn handles_nie_call(checker: &Checker<'_>, call: &ExprCall, lambda: Option<TextRange>) -> bool {
    let sem = checker.semantic();
    if lambda.is_none()
        && sem.matches_qualified_name(&call.func, &["contextlib", "suppress"])
        && imported(checker, &call.func, "contextlib")
    {
        return call
            .arguments
            .args
            .iter()
            .any(|a| !a.is_starred_expr() && catches_nie(checker, a));
    }
    let idx = match call.func.as_ref() {
        Expr::Attribute(a) if a.attr.as_str() == "assertRaises" => 1,
        Expr::Attribute(a) if a.attr.as_str() == "assertRaisesRegex" => 2,
        f if sem.matches_qualified_name(f, &["pytest", "raises"])
            && imported(checker, f, "pytest") =>
        {
            1
        }
        _ => return false,
    };
    call.arguments
        .find_argument_value("expected_exception", 0)
        .is_some_and(|exc| catches_nie(checker, exc))
        && lambda.is_none_or(|r| call.arguments.args.get(idx).is_some_and(|a| a.range() == r))
}
