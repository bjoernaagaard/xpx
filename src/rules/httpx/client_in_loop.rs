use ruff_python_ast::helpers::is_compound_statement;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprName, Number, Stmt, StmtWith};
use ruff_python_semantic::{BindingKind, NodeId, ScopeKind, SemanticModel};
use ruff_text_size::{Ranged, TextRange};

use super::{httpx_client_name, is_httpx_symbol};
use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{in_raises_context, lists_every_argument, unique_eager_binding};

pub static RULE: RuleMeta = RuleMeta {
    id: "httpx/client-in-loop",
    name: "client-in-loop",
    pack: Pack::Httpx,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Reuse a managed HTTPX client across repeated requests.",
};

const FRESH: &str = "This creates a separate HTTPX connection pool on each iteration. If requests can share cookies, connections, and settings, move the client context outside the loop.";
const BYPASS: &str = "This call bypasses the enclosing HTTPX client inside the loop. If requests can share cookies, connections, and settings, use that client's matching request method instead.";

// Several calls in one loop may share the same enclosing client and module import.
const MAX_REFERENCES: usize = 128;

pub(super) fn is_verb(name: &str) -> bool {
    matches!(
        name,
        "get" | "post" | "put" | "patch" | "delete" | "head" | "options" | "request"
    )
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    let Some(parent) = sem.current_statement_parent() else {
        return;
    };
    let body = match parent {
        Stmt::For(stmt) => &stmt.body,
        Stmt::While(stmt) => &stmt.body,
        _ => return,
    };
    if !in_body(body, call.range())
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
        || !matches!(
            sem.current_scope().kind,
            ScopeKind::Module | ScopeKind::Function(_)
        )
    {
        return;
    }

    let message = match sem.current_statement() {
        Stmt::With(with)
            if sem.current_expression_parent().is_none()
                && matches!(with.items.as_slice(), [item] if item.context_expr.range() == call.range())
                && managed_client(checker, with, Some(parent.range())) =>
        {
            FRESH
        }
        stmt if !is_compound_statement(stmt)
            && !sem.in_async_context()
            && is_httpx_symbol(
                checker,
                &call.func,
                |path| matches!(path, ["httpx", verb] if is_verb(verb) && compatible_request(verb, &call.arguments)),
            )
            && has_enclosing_client(checker)
            && !member_overridden(checker, &call.func) =>
        {
            BYPASS
        }
        _ => return,
    };
    if !in_raises_context(checker) {
        checker.report(&RULE, call.range(), message);
    }
}

fn in_body(body: &[Stmt], range: TextRange) -> bool {
    body.first()
        .is_some_and(|first| first.start() <= range.start())
        && body.last().is_some_and(|last| range.end() <= last.end())
}

fn compatible_request(verb: &str, args: &Arguments) -> bool {
    // `request` takes (method, url); each other verb takes just (url).
    let url_index = usize::from(verb == "request");
    let supplied_once =
        |name, index| args.args.get(index).is_some() != args.find_keyword(name).is_some();
    args.args.len() <= url_index + 1
        && lists_every_argument(args)
        && supplied_once("url", url_index)
        && (verb != "request" || supplied_once("method", 0))
        && args.keywords.iter().all(|kw| match kw.arg.as_deref() {
            Some("url" | "params" | "headers" | "timeout" | "follow_redirects") => true,
            Some("method") => verb == "request",
            Some("json" | "content" | "data" | "files") => {
                matches!(verb, "request" | "post" | "patch" | "put")
            }
            _ => false,
        })
}

fn has_enclosing_client(checker: &Checker<'_>) -> bool {
    // Start outside the loop, never inside another function's client lifetime.
    for stmt in checker.semantic().current_statements().skip(2).take(32) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) | Stmt::Try(_) => break,
            Stmt::With(with) if managed_client(checker, with, None) => return true,
            _ => {}
        }
    }
    false
}

// A fresh client can keep a stable base URL. A client replacing a module request
// must not introduce one, even if the URL is constant.
fn managed_client(checker: &Checker<'_>, with: &StmtWith, fresh_loop: Option<TextRange>) -> bool {
    let [item] = with.items.as_slice() else {
        return false;
    };
    let (Expr::Call(ctor), Some(Expr::Name(target))) =
        (&item.context_expr, item.optional_vars.as_deref())
    else {
        return false;
    };
    let sem = checker.semantic();
    let expected = if with.is_async {
        "AsyncClient"
    } else {
        "Client"
    };
    if with.is_async != sem.in_async_context()
        || !ctor.arguments.args.is_empty()
        || httpx_client_name(checker, &ctor.func) != Some(expected)
        || member_overridden(checker, &ctor.func)
        || fresh_loop.is_some_and(|span| {
            expr_head_name(&ctor.func)
                .and_then(|name| sem.resolve_name(name))
                .is_none_or(|id| span.contains_range(sem.binding(id).range()))
        })
        || !ctor
            .arguments
            .keywords
            .iter()
            .all(|kw| match kw.arg.as_deref() {
                Some("timeout") => {
                    kw.value
                        .as_number_literal_expr()
                        .is_some_and(|n| matches!(n.value, Number::Int(_) | Number::Float(_)))
                        || (fresh_loop.is_some() && kw.value.is_none_literal_expr())
                }
                Some("base_url") => {
                    fresh_loop.is_some_and(|span| stable_base_url(checker, &kw.value, span))
                }
                _ => false,
            })
    {
        return false;
    }

    // `as target` is a store, not a resolved load. Check its exact binding and
    // use Astral's recorded references rather than walking the suite again.
    let scope = sem.current_scope();
    let Some(id) = scope.get(&target.id) else {
        return false;
    };
    let binding = sem.binding(id);
    matches!(binding.kind, BindingKind::WithItemVar)
        && binding.range() == target.range()
        && scope.shadowed_binding(id).is_none()
        && !scope.uses_star_imports()
        && sem.rebinding_scopes(id).is_none()
        && !checker.externally_rebound(sem.scope_id, &target.id)
        && !has_class_scope_name_collision(sem, &target.id)
        && (fresh_loop.is_none()
            || (!binding.references.is_empty() && !reads_previous_client(checker, target)))
        && binding.references.len() <= MAX_REFERENCES
        && binding.references().all(|id| {
            let reference = sem.reference(id);
            let Some(node) = reference.expression_id() else {
                return false;
            };
            reference.scope_id() == sem.scope_id
                && in_body(&with.body, reference.range())
                && direct_request(sem, node, with)
        })
}

// Earlier reads can refer to the previous iteration's client but have no
// resolved binding in the forward pass. Bound the prefix even in generated loops.
fn reads_previous_client(checker: &Checker<'_>, target: &ExprName) -> bool {
    let Some(outer) = checker
        .semantic()
        .current_statements()
        .take_while(|stmt| !stmt.is_function_def_stmt())
        .filter(|stmt| matches!(stmt, Stmt::For(_) | Stmt::While(_)))
        .last()
    else {
        return false;
    };
    let prefix = checker
        .tokens()
        .in_range(TextRange::new(outer.start(), target.start()));
    prefix.len() > 2048
        || prefix.iter().any(|token| {
            (token.kind() == TokenKind::Identifier || token.kind().is_soft_keyword())
                && checker.slice(token) == target.id.as_str()
        })
}

fn direct_request(sem: &SemanticModel<'_>, node: NodeId, with: &StmtWith) -> bool {
    let mut parents = sem.expressions(node).skip(1);
    let (Some(Expr::Attribute(attr)), Some(Expr::Call(request))) = (parents.next(), parents.next())
    else {
        return false;
    };
    if !is_verb(&attr.attr)
        || request.func.range() != attr.range()
        || with.is_async != matches!(parents.next(), Some(Expr::Await(_)))
    {
        return false;
    }
    // Don't count deferred expressions, retry handlers or expected failures as
    // evidence of an ordinary request. Stop at the owning context manager.
    for stmt in sem.statements(node).take(32) {
        match stmt {
            Stmt::With(owner) => return owner.range() == with.range(),
            Stmt::TypeAlias(_) | Stmt::Try(_) | Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                return false;
            }
            Stmt::AnnAssign(ann) if ann.annotation.range().contains_range(request.range()) => {
                return false;
            }
            _ => {}
        }
    }
    false
}

fn stable_base_url(checker: &Checker<'_>, value: &Expr, span: TextRange) -> bool {
    value.is_string_literal_expr()
        || (value.is_name_expr()
            && unique_eager_binding(checker, value, None).is_some_and(|id| {
                let sem = checker.semantic();
                let binding = sem.binding(id);
                !sem.scopes[binding.scope].uses_star_imports()
                    && binding.end() <= span.start()
                    && !matches!(
                        binding.kind,
                        BindingKind::Global(_)
                            | BindingKind::Nonlocal(_, _)
                            | BindingKind::Annotation
                            | BindingKind::Deletion
                            | BindingKind::UnboundException(_)
                    )
            }))
}

// Writing httpx.Client or httpx.get doesn't rebind the module name.
fn member_overridden(checker: &Checker<'_>, func: &Expr) -> bool {
    let Expr::Attribute(member) = func else {
        return false;
    };
    let sem = checker.semantic();
    let Some(id) = expr_head_name(func).and_then(|name| sem.resolve_name(name)) else {
        return true;
    };
    let binding = sem.binding(id);
    if binding.references.len() > MAX_REFERENCES {
        return true;
    }
    let name = member.attr.as_str();
    binding.references().any(|id| {
        let reference = sem.reference(id);
        let Some(node) = reference.expression_id() else {
            return false;
        };
        match sem.expressions(node).nth(1) {
            Some(Expr::Attribute(attr)) => attr.attr.as_str() == name && !attr.ctx.is_load(),
            Some(Expr::Call(call)) => {
                let [object, key, ..] = call.arguments.args.as_ref() else {
                    return false;
                };
                object.range() == reference.range()
                    && matches!(
                        sem.resolve_builtin_symbol(&call.func),
                        Some("setattr" | "delattr")
                    )
                    && !matches!(key, Expr::StringLiteral(s) if s.value.to_str() != name)
            }
            _ => false,
        }
    })
}
