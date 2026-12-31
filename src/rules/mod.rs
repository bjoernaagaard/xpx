use std::path::{Component, Path};

use ruff_python_ast::helpers::{any_over_expr, map_callable};
use ruff_python_ast::name::UnqualifiedName;
use ruff_python_ast::traversal::{self, EnclosingSuite};
use ruff_python_ast::{
    ArgOrKeyword, Arguments, CmpOp, Decorator, Expr, ExprAttribute, ExprCall, ExprName, Number,
    Stmt, UnaryOp,
};
use ruff_python_semantic::{BindingId, BindingKind, Scope, ScopeId};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::{has_class_scope_name_collision, is_unconditional_in_scope};
use crate::registry::define_packs;

define_packs!(rules);

/// Returns `true` inside a `with` block that expects an error or a warning.
fn in_raises_context(checker: &Checker<'_>) -> bool {
    let is_expectation = |expr: &Expr| {
        matches!(
            last_identifier(expr),
            Some(
                "raises"
                    | "warns"
                    | "assertRaises"
                    | "assertRaisesRegex"
                    | "assertWarns"
                    | "assertWarnsRegex"
            )
        )
    };
    checker.semantic().current_statements().any(|stmt| {
        matches!(stmt, Stmt::With(with)
            if with.items.iter().any(|item| any_over_expr(&item.context_expr, is_expectation)))
    })
}

/// `name` for the expressions `name` and `<object>.name`.
fn last_identifier(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

/// Returns `true` if a call passes `**mapping`, which can hold any argument.
fn has_keyword_unpacking(arguments: &Arguments) -> bool {
    arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

fn keyword_value<'a>(call: &'a ExprCall, name: &str) -> Option<&'a Expr> {
    call.arguments.find_keyword(name).map(|kw| &kw.value)
}

/// Returns `true` for a string literal that is one of `options` ignoring case.
fn is_option(expr: &Expr, options: &[&str]) -> bool {
    matches!(expr, Expr::StringLiteral(string)
        if options.iter().any(|option| string.value.to_str().eq_ignore_ascii_case(option)))
}

/// The value of an integer literal, capped at `i64::MAX`.
fn int_value(expr: &Expr) -> Option<i64> {
    match expr {
        Expr::NumberLiteral(number) => match &number.value {
            Number::Int(value) => Some(value.as_i64().unwrap_or(i64::MAX)),
            _ => None,
        },
        _ => None,
    }
}

fn is_nonpositive_int_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => matches!(&num.value, Number::Int(v) if v.as_i64() == Some(0)),
        Expr::UnaryOp(unary) if unary.op == UnaryOp::USub => is_integer_literal(&unary.operand),
        _ => false,
    }
}

fn is_name(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Name(found) if found.id.as_str() == name)
}

/// Returns `true` for a whole number without a sign.
fn is_integer_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if matches!(number.value, Number::Int(_)))
}

/// Returns `true` if evaluating `expr` twice is free of call/mutation side effects (e.g.
/// `df["pair"]`, `self.df["pair"]`, not `next(frames)["pair"]`).
fn is_repeatable_receiver(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_)
        | Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::Attribute(attr) => is_repeatable_receiver(&attr.value),
        Expr::Subscript(sub) => {
            is_repeatable_receiver(&sub.value) && is_repeatable_receiver(&sub.slice)
        }
        Expr::Tuple(tuple) => tuple.elts.iter().all(is_repeatable_receiver),
        _ => false,
    }
}

/// Split `receiver.method(arguments)`.
fn method_call(expr: &Expr) -> Option<(&ExprAttribute, &Arguments)> {
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    Some((attr, &call.arguments))
}

/// `argument` in `name(argument)`, where `name` is a builtin.
fn builtin_argument<'a>(checker: &Checker<'_>, expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let ([argument], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    checker
        .semantic()
        .match_builtin_expr(&call.func, name)
        .then_some(argument)
}

/// Test files, `conftest.py` and everything below a `tests` folder.
fn is_test_path(path: &Path) -> bool {
    let in_tests = path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "tests"));
    in_tests
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".py"))
            .is_some_and(|stem| {
                stem == "conftest" || stem.starts_with("test_") || stem.ends_with("_test")
            })
}

/// Seed checks also recognize test_ files with a mixed-case Python extension.
fn is_ignored_test_path(path: &Path) -> bool {
    is_test_path(path)
        || (path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("test_")))
}

/// Returns `true` if each argument is a literal, without `*args` or `**kwargs`.
fn has_only_literals(arguments: &Arguments) -> bool {
    arguments.args.iter().all(Expr::is_literal_expr)
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.is_some() && keyword.value.is_literal_expr())
}

/// Returns `true` for a scalar literal or a container (`list`, `tuple`, `set`, `dict`)
/// built recursively from pure literals without unpacking.
fn is_pure_literal(expr: &Expr) -> bool {
    match expr {
        Expr::List(list) => list.elts.iter().all(is_pure_literal),
        Expr::Tuple(tuple) => tuple.elts.iter().all(is_pure_literal),
        Expr::Set(set) => set.elts.iter().all(is_pure_literal),
        Expr::Dict(dict) => dict.items.iter().all(|item| {
            item.key.as_ref().is_some_and(is_pure_literal) && is_pure_literal(&item.value)
        }),
        _ => crate::edits::is_scalar_literal(expr),
    }
}

/// Returns `false` for a call with `*args` or `**kwargs`, which can hold any argument.
fn lists_every_argument(arguments: &Arguments) -> bool {
    !arguments.iter_source_order().any(ArgOrKeyword::is_variadic)
}

/// `{1, 2}`, a set comprehension, `set(values)` or `frozenset(values)`.
fn is_set(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::Set(_) | Expr::SetComp(_) => true,
        Expr::Call(call) => matches!(
            checker.semantic().resolve_builtin_symbol(&call.func),
            Some("set" | "frozenset")
        ),
        _ => false,
    }
}

/// Returns `true` for `<`, `<=`, `>`, `>=`, `==` and `!=`.
fn is_value_comparison(op: CmpOp) -> bool {
    !matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot)
}

/// The suite containing a statement, including at module level.
fn enclosing_suite<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    statement: &'a Stmt,
    parent: Option<&'a Stmt>,
) -> Option<EnclosingSuite<'a>> {
    match parent {
        Some(parent) => traversal::suite(statement, parent),
        None => EnclosingSuite::new(checker.module_body(), statement.into()),
    }
}

fn current_suite<'a>(checker: &Checker<'a>) -> Option<EnclosingSuite<'a>> {
    let semantic = checker.semantic();
    enclosing_suite(
        checker,
        semantic.current_statement(),
        semantic.current_statement_parent(),
    )
}

fn previous_siblings<'a>(suite: &'a EnclosingSuite<'_>) -> &'a [Stmt] {
    &suite[..suite.len() - suite.next_siblings().len() - 1]
}

/// Enclosing suites from the outermost in this function, class or module to the current one.
fn suites_in_scope<'a>(checker: &Checker<'a>) -> Vec<EnclosingSuite<'a>> {
    let semantic = checker.semantic();
    let mut suites = Vec::new();
    for id in semantic.current_statement_ids() {
        let stmt = semantic.statement(id);
        let parent = semantic.parent_statement(id);
        if let Some(suite) = enclosing_suite(checker, stmt, parent) {
            suites.push(suite);
        }
        if matches!(parent, Some(Stmt::FunctionDef(_) | Stmt::ClassDef(_))) {
            break;
        }
    }
    suites.reverse();
    suites
}

/// Both Nixtla contracts require a direct call in the same suite as its predecessor.
fn previous_statement<'a>(checker: &Checker<'a>) -> Option<&'a Stmt> {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    if semantic.current_expression_parent().is_some()
        || !matches!(
            stmt,
            Stmt::Expr(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Return(_)
        )
    {
        return None;
    }
    current_suite(checker)?.previous_sibling()
}

fn find_prior_assignment<'a>(block: &'a [Stmt], name: &str) -> Option<&'a Expr> {
    for stmt in block.iter().rev() {
        match stmt {
            Stmt::Assign(assign)
                if assign.targets.len() == 1 && is_name(&assign.targets[0], name) =>
            {
                return Some(assign.value.as_ref());
            }
            Stmt::AnnAssign(ann) if is_name(&ann.target, name) => {
                return ann.value.as_deref();
            }
            _ if stmt_binds_name(stmt, name) => return None,
            _ => {}
        }
    }
    None
}

fn stmt_binds_name(stmt: &Stmt, name: &str) -> bool {
    match stmt {
        Stmt::Assign(a) => a.targets.iter().any(|t| expr_assigns_name(t, name)),
        Stmt::AnnAssign(a) => a.value.is_some() && expr_assigns_name(&a.target, name),
        Stmt::AugAssign(a) => expr_assigns_name(&a.target, name),
        Stmt::Delete(d) => d.targets.iter().any(|t| expr_assigns_name(t, name)),
        _ => false,
    }
}

fn expr_assigns_name(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(n) => n.id.as_str() == name,
        Expr::Tuple(t) => t.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::List(l) => l.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::Starred(s) => expr_assigns_name(&s.value, name),
        _ => false,
    }
}

/// Recognize model.fit(...), model = model.fit(...), and model = Constructor(...).fit(...).
fn extract_fit_stmt(stmt: &Stmt) -> Option<(&str, &ExprCall, Option<&ExprCall>)> {
    let (target, call) = match stmt {
        Stmt::Expr(stmt) => (None, stmt.value.as_call_expr()?),
        Stmt::Assign(assign) => {
            let [Expr::Name(target)] = assign.targets.as_slice() else {
                return None;
            };
            (Some(target.id.as_str()), assign.value.as_call_expr()?)
        }
        _ => return None,
    };
    let attr = call.func.as_attribute_expr()?;
    if attr.attr.as_str() != "fit" {
        return None;
    }
    match attr.value.as_ref() {
        Expr::Name(model) if target.is_none_or(|name| model.id == name) => {
            Some((model.id.as_str(), call, None))
        }
        Expr::Call(ctor) => Some((target?, call, Some(ctor))),
        _ => None,
    }
}

/// A class-local name without a value yet falls back to globals, skipping
/// enclosing functions. Trust only direct assignments and imports that
/// completed before the use, including when the use is on an assignment RHS.
fn ambiguous_class_binding(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    if !sem.current_scope().kind.is_class() {
        return false;
    }
    let Some(head) = expr_head_name(expr) else {
        return false;
    };
    let Some(latest_id) = sem.current_scope().get(&head.id) else {
        return false;
    };
    let max_end = if let Some(&cached) = checker.class_binding_end_cache.borrow().get(&latest_id) {
        cached
    } else {
        let mut max_end = Some(ruff_text_size::TextSize::new(0));
        for id in sem.current_scope().get_all(&head.id) {
            let binding = sem.binding(id);
            let direct = matches!(binding.kind, BindingKind::Assignment)
                || binding.as_any_import().is_some();
            let stmt_end = binding
                .statement(sem)
                .filter(|stmt| direct && is_unconditional_in_scope(checker, binding.scope, stmt))
                .map(Ranged::end);
            match (max_end, stmt_end) {
                (Some(prev), Some(end)) => max_end = Some(prev.max(end)),
                _ => {
                    max_end = None;
                    break;
                }
            }
        }
        checker
            .class_binding_end_cache
            .borrow_mut()
            .insert(latest_id, max_end);
        max_end
    };
    max_end.is_none_or(|end| end > head.start())
}

fn direct_class_binding_before(checker: &Checker<'_>, id: BindingId, head: &ExprName) -> bool {
    let sem = checker.semantic();
    let binding = sem.binding(id);
    (matches!(binding.kind, BindingKind::Assignment) || binding.as_any_import().is_some())
        && binding.statement(sem).is_some_and(|stmt| {
            stmt.end() <= head.start() && is_unconditional_in_scope(checker, binding.scope, stmt)
        })
}

/// Require the recorded load to be the sole, still-current binding before inspecting
/// its origin. `only_binding` rejects earlier bindings, not later reassignments.
fn unique_eager_binding(
    checker: &Checker<'_>,
    expr: &Expr,
    decorated_func: Option<&ruff_python_ast::StmtFunctionDef>,
) -> Option<BindingId> {
    let sem = checker.semantic();
    let eval_scope = checker.evaluation_scope();
    let head = expr_head_name(expr)?;
    let name = head.id.as_str();
    let id = sem.only_binding(head)?;
    let binding = sem.binding(id);
    if sem.scopes[binding.scope].get(name) != Some(id)
        || has_class_scope_name_collision(sem, name)
        || checker.externally_rebound(binding.scope, name)
        || sem.rebinding_scopes(id).is_some()
        || checker.is_shadowed_by_type_param_in_scope(
            name,
            Some(binding.scope),
            eval_scope,
            decorated_func,
        )
    {
        return None;
    }
    let scope = &sem.scopes[eval_scope];
    if scope.kind.is_class()
        && let Some(local) = scope.get(name)
    {
        if local != id {
            // Before a class-local is set, Python looks in globals, never a closure.
            let stmt = sem.binding(local).statement(sem)?;
            return (binding.scope.is_global()
                && scope.shadowed_binding(local).is_none()
                && stmt.start() >= head.end()
                && is_unconditional_in_scope(checker, eval_scope, stmt))
            .then_some(id);
        }
        if matches!(binding.kind, BindingKind::WithItemVar) {
            let Stmt::With(with) = binding.statement(sem)? else {
                return None;
            };
            return (with.body.first()?.start() <= head.start()
                && head.end() <= with.body.last()?.end())
            .then_some(id);
        }
        return direct_class_binding_before(checker, id, head).then_some(id);
    }
    // Ruff skips all enclosing classes, including consecutive nested classes.
    (sem.lookup_symbol_in_scope(name, eval_scope, false)
        .binding_id()
        == Some(id))
    .then_some(id)
}

fn is_unshadowed_builtin(checker: &Checker<'_>, name: &str) -> bool {
    let sem = checker.semantic();
    sem.has_builtin_binding(name)
        && !checker.is_shadowed_by_active_type_param(name, None)
        && !sem.current_scopes().any(Scope::uses_star_imports)
        && !sem
            .current_scopes()
            .filter(|s| !s.kind.is_class())
            .flat_map(|s| s.get_all(name))
            .any(|bid| !sem.binding(bid).kind.is_builtin())
        && !checker.externally_rebound(ScopeId::global(), name)
}

fn is_deprecated_decorator(checker: &Checker<'_>, decorator: &Decorator) -> bool {
    let callee = map_callable(&decorator.expression);
    let sem = checker.semantic();
    if let Some(qn) = sem.resolve_qualified_name(callee) {
        if !matches!(
            qn.segments(),
            ["warnings" | "typing_extensions", "deprecated"]
        ) {
            return false;
        }
        if checker.resolves_unambiguously_to_any_module(callee, &["warnings", "typing_extensions"])
        {
            return true;
        }
        return UnqualifiedName::from_expr(callee).is_some_and(|name| {
            matches!(
                name.segments(),
                ["warnings" | "typing_extensions", "deprecated"]
            )
        }) && crate::checker::expr_head_name(callee).is_some_and(|head| {
            sem.only_binding(head).is_some_and(|bid| {
                let b = sem.binding(bid);
                sem.rebinding_scopes(bid).is_none()
                    && !checker.externally_rebound(b.scope, head.id.as_str())
                    && sem.scopes[b.scope].get(head.id.as_str()) == Some(bid)
            })
        });
    }
    if crate::checker::expr_head_name(callee)
        .and_then(|head| sem.resolve_name(head))
        .is_some()
    {
        return false;
    }
    UnqualifiedName::from_expr(callee).is_some_and(|name| {
        matches!(
            name.segments(),
            ["deprecated"] | ["warnings" | "typing_extensions", "deprecated"]
        )
    })
}
