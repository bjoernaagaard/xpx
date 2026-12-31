use ruff_python_ast::{Expr, Stmt, StmtWith};
use ruff_python_semantic::{BindingKind, ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::is_unconditional_in_scope;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/catch-warnings-action",
    name: "catch-warnings-action",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Pass action and optional category directly to warnings.catch_warnings on Python 3.11+.",
};

const ACTIONS: [&str; 4] = ["always", "default", "error", "ignore"];
const CATEGORIES: [&str; 3] = ["UserWarning", "FutureWarning", "ResourceWarning"];

pub fn check(checker: &mut Checker<'_>, with_stmt: &StmtWith) {
    let ([item], Some(Stmt::Expr(first))) = (with_stmt.items.as_slice(), with_stmt.body.first())
    else {
        return;
    };
    let (Some(ctx), Some(filter)) = (item.context_expr.as_call_expr(), first.value.as_call_expr())
    else {
        return;
    };
    let a = &ctx.arguments;
    let valid_ctx = a.is_empty()
        || (a.len() == 1
            && a.find_keyword("record")
                .is_some_and(|kw| kw.value.is_boolean_literal_expr()));
    let sem = checker.semantic();
    if with_stmt.is_async
        || with_stmt.body.len() < 2
        || sem.current_scope().kind.is_class()
        || sem.global_scope().uses_star_imports()
        || !valid_ctx
        || !filter.arguments.keywords.is_empty()
    {
        return;
    }
    let Some((action, category)) = parse_filter_args(checker, &filter.arguments.args) else {
        return;
    };
    let (Some(ctx_head), Some(filter_head)) = (
        warnings_callee(checker, &ctx.func, "catch_warnings"),
        warnings_callee(checker, &filter.func, "simplefilter"),
    ) else {
        return;
    };
    let disallow = [Some(ctx_head), Some(filter_head), category];
    if let Some(target) = item.optional_vars.as_deref()
        && !valid_target(checker, target, disallow)
    {
        return;
    }
    let args = match category {
        Some(cat) => format!("action=\"{action}\", category={cat}"),
        None => format!("action=\"{action}\""),
    };
    let msg = format!(
        "On Python 3.11+, pass `{args}` to `catch_warnings` and remove this `simplefilter` call. Keep any `record` setting and `as` target."
    );
    checker.report(&RULE, filter.range(), msg);
}

fn parse_filter_args(
    checker: &Checker<'_>,
    args: &[Expr],
) -> Option<(&'static str, Option<&'static str>)> {
    let (action_expr, cat_expr) = match args {
        [action] => (action, None),
        [action, category] => (action, Some(category)),
        _ => return None,
    };
    let action_lit = action_expr.as_string_literal_expr()?.value.to_str();
    let action = ACTIONS.into_iter().find(|&a| a == action_lit)?;
    let Some(expr) = cat_expr else {
        return Some((action, None));
    };
    let cat_id = expr.as_name_expr()?.id.as_str();
    let cat = CATEGORIES.into_iter().find(|&c| c == cat_id)?;
    let sem = checker.semantic();
    (sem.match_builtin_expr(expr, cat)
        && sem.has_builtin_binding(cat)
        && !checker.externally_rebound(ScopeId::global(), cat)
        && !checker.is_shadowed_by_active_type_param(cat, None))
    .then_some((action, Some(cat)))
}

fn has_class_mangle_collision(checker: &Checker<'_>, name: &str) -> bool {
    let sem = checker.semantic();
    name.starts_with('_') && name.contains("__") && sem.current_scopes().any(|s| s.kind.is_class())
}

fn warnings_callee<'a>(checker: &Checker<'_>, func: &'a Expr, member: &str) -> Option<&'a str> {
    let (head, scope) = expr_head_name(func).zip(checker.eager_head_binding_scope(func))?;
    let sem = checker.semantic();
    if has_class_mangle_collision(checker, &head.id)
        || !sem.matches_qualified_name(func, &["warnings", member])
        || !checker.resolves_unambiguously_to_module(func, "warnings")
        || checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
    {
        return None;
    }
    let (mut precedes, mut ok) = (scope != sem.scope_id, true);
    for id in sem.scopes[scope].get_all(&head.id) {
        let b = sem.binding(id);
        if b.as_any_import().is_some() {
            let stmt = b.statement(sem)?;
            ok &= is_unconditional_in_scope(checker, scope, stmt);
            precedes |= stmt.end() <= func.start();
        }
    }
    (ok && precedes).then_some(head.id.as_str())
}

fn valid_target(checker: &Checker<'_>, target: &Expr, disallow: [Option<&str>; 3]) -> bool {
    let Some(name) = target.as_name_expr() else {
        return false;
    };
    let (id, sem) = (name.id.as_str(), checker.semantic());
    let scope = sem.current_scope();
    let mut bindings = scope.get_all(id);
    matches!(scope.kind, ScopeKind::Function(_))
        && !checker.in_loop()
        && !has_class_mangle_collision(checker, id)
        && !disallow.contains(&Some(id))
        && !checker.externally_rebound(sem.scope_id, id)
        && matches!(
            (bindings.next(), bindings.next()),
            (Some(bid), None)
                if matches!(sem.binding(bid).kind, BindingKind::WithItemVar)
                    && sem.binding(bid).range() == name.range()
                    && sem.rebinding_scopes(bid).is_none()
        )
}
