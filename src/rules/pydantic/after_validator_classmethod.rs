use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_python_semantic::{Imported, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, is_name, is_unshadowed_builtin, unique_eager_binding};

pub static RULE: RuleMeta = RuleMeta {
    id: "pydantic/after-validator-classmethod",
    name: "after-validator-classmethod",
    pack: Pack::Pydantic,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use an instance method instead of `@classmethod` for Pydantic after model validators.",
};

const MESSAGE: &str = "Pydantic 2.12+ deprecates after model validators defined as classmethods. Use an instance method.";

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let [outer, inner] = func.decorator_list.as_slice() else {
        return;
    };
    let Expr::Call(call) = &outer.expression else {
        return;
    };
    if !is_name(&inner.expression, "classmethod")
        || !call.arguments.args.is_empty()
        || call.arguments.keywords.len() != 1
    {
        return;
    }
    let Some(mode) = call.arguments.find_keyword("mode") else {
        return;
    };
    if !matches!(&mode.value, Expr::StringLiteral(s) if s.value.to_str() == "after") {
        return;
    }

    let semantic = checker.semantic();
    if !matches!(semantic.current_scope().kind, ScopeKind::Class(_))
        || !matches!(semantic.current_statement_parent(), Some(Stmt::ClassDef(_)))
    {
        return;
    }

    if !is_pydantic_model_validator(checker, &call.func)
        || !is_unshadowed_classmethod(checker, &inner.expression)
    {
        return;
    }

    checker.report(&RULE, inner.range(), MESSAGE);
}

fn is_pydantic_model_validator(checker: &Checker<'_>, callee: &Expr) -> bool {
    let semantic = checker.semantic();
    if !(semantic.matches_qualified_name(callee, &["pydantic", "model_validator"])
        || semantic.matches_qualified_name(
            callee,
            &["pydantic", "functional_validators", "model_validator"],
        ))
    {
        return false;
    }
    if unique_eager_binding(checker, callee, None).is_some() {
        return checker.resolves_unambiguously_to_module(callee, "pydantic");
    }
    is_repeated_pydantic_import(checker, callee)
}

fn is_repeated_pydantic_import(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Some(head) = expr_head_name(expr) else {
        return false;
    };
    let semantic = checker.semantic();
    if has_class_scope_name_collision(semantic, head.id.as_str())
        || ambiguous_class_binding(checker, expr)
    {
        return false;
    }
    let Some(resolved_id) = semantic.resolve_name(head) else {
        return false;
    };
    let binding_scope = semantic.binding(resolved_id).scope;
    !checker.is_shadowed_by_active_type_param(head.id.as_str(), Some(binding_scope))
        && semantic
            .lookup_symbol(head.id.as_str())
            .binding_id()
            .is_some_and(|id| semantic.binding(id).scope == binding_scope)
        && checker.resolves_unambiguously_to_module(expr, "pydantic")
}

fn is_unshadowed_classmethod(checker: &Checker<'_>, expr: &Expr) -> bool {
    if !checker.semantic().match_builtin_expr(expr, "classmethod") {
        return false;
    }
    if is_unshadowed_builtin(checker, "classmethod") {
        return !ambiguous_class_binding(checker, expr);
    }
    is_explicit_builtin_classmethod(checker, expr)
}

fn is_explicit_builtin_classmethod(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Name(head) = expr else {
        return false;
    };
    if ambiguous_class_binding(checker, expr) {
        return false;
    }
    let semantic = checker.semantic();
    let Some(resolved_id) = semantic.resolve_name(head) else {
        return false;
    };
    let binding = semantic.binding(resolved_id);
    let binding_scope = binding.scope;
    if checker.is_shadowed_by_active_type_param("classmethod", Some(binding_scope))
        || semantic.lookup_symbol("classmethod").binding_id() != Some(resolved_id)
        || semantic.rebinding_scopes(resolved_id).is_some()
        || checker.externally_rebound(binding_scope, "classmethod")
    {
        return false;
    }
    let scope = &semantic.scopes[binding_scope];
    if scope.uses_star_imports()
        || binding
            .as_any_import()
            .is_none_or(|import| import.qualified_name().segments() != ["builtins", "classmethod"])
    {
        return false;
    }
    match scope.shadowed_binding(resolved_id) {
        None => true,
        Some(prev) => {
            semantic.binding(prev).kind.is_builtin() && scope.shadowed_binding(prev).is_none()
        }
    }
}
