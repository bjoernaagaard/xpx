use ruff_python_ast::helpers::{is_docstring_stmt, map_subscript};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_python_semantic::analyze::function_type::{self, FunctionType};
use ruff_python_semantic::{BindingKind, ScopeId, ScopeKind, SemanticModel};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_name, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/userdict-popitem-bypasses-override",
    name: "userdict-popitem-bypasses-override",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Python 3.15 changes UserDict.popitem() removal order and bypasses __delitem__.",
};

pub fn check(checker: &mut Checker<'_>, class: &StmtClassDef) {
    let Some(scope) = checker.scope_id_for_range(class.range()) else {
        return;
    };
    let sem = checker.semantic();
    let has_hook = sem.scopes[scope].get_all("__delitem__").any(|id| {
        matches!(sem.binding(id).statement(sem), Some(Stmt::FunctionDef(method))
            if !only_forwards(sem, method))
    });
    if has_hook && inherits_popitem(checker, scope) {
        let span = super::definition_range(
            checker,
            class.range(),
            &class.decorator_list,
            class.name.start(),
        );
        checker.report(
            &RULE,
            span,
            "On Python 3.15, popitem() and inherited clear() delete from self.data without calling \
             this __delitem__. Add `popitem = MutableMapping.popitem` (from collections.abc) \
             to keep the 3.14 behaviour.",
        );
    }
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    if let Some(scope) = instance_class(checker.semantic(), &attr.value)
        && inherits_popitem(checker, scope)
    {
        checker.report(
            &RULE,
            call.range(),
            "On Python 3.15, UserDict.popitem() removes the newest entry; 3.14 and earlier \
             remove the first key from iter(self) (normally the oldest). To keep that order use \
             `key = next(iter(self))` with `self.pop(key)` (handle StopIteration if empty).",
        );
    }
}

fn instance_class(sem: &SemanticModel<'_>, receiver: &Expr) -> Option<ScopeId> {
    let receiver = receiver.as_name_expr()?;
    let id = sem.only_binding(receiver)?;
    let binding = sem.binding(id);
    let mut scopes = sem
        .current_scope_ids()
        .skip_while(|&id| matches!(sem.scopes[id].kind, ScopeKind::Generator { .. }));
    let scope = scopes.next()?;
    let ScopeKind::Function(method) = sem.scopes[scope].kind else {
        return None;
    };
    let parent = scopes.next()?;
    if binding.scope != scope
        || !matches!(binding.kind, BindingKind::Argument)
        || sem.scopes[scope].get(&receiver.id) != Some(id)
        || sem.rebinding_scopes(id).is_some()
        || first_parameter(method)? != receiver.id.as_str()
    {
        return None;
    }
    let kind = function_type::classify(
        &method.name,
        &method.decorator_list,
        &sem.scopes[parent],
        sem,
        &[],
        &[],
    );
    matches!(kind, FunctionType::Method).then_some(parent)
}

fn inherits_popitem(checker: &Checker<'_>, mut scope: ScopeId) -> bool {
    let sem = checker.semantic();
    // Follow only a single, unambiguous base at each step. Bound work per candidate
    // even for generated files containing very long inheritance chains.
    for _ in 0..32 {
        let ScopeKind::Class(class) = sem.scopes[scope].kind else {
            return false;
        };
        let [base] = class.bases() else {
            return false;
        };
        // Class scope includes overrides in conditional and exception handlers,
        // but not unrelated bindings inside methods or nested classes.
        if sem.scopes[scope]
            .get_all("popitem")
            .any(|id| !matches!(sem.binding(id).kind, BindingKind::Annotation))
        {
            return false;
        }
        let base = map_subscript(base);
        let Some(head) = expr_head_name(base) else {
            return false;
        };
        let Some(id) = sem.resolve_name(head) else {
            return false;
        };
        if class.type_params.as_ref().is_some_and(|params| {
            params
                .type_params
                .iter()
                .any(|p| p.name().as_str() == head.id)
        }) {
            return false;
        }
        if sem.matches_qualified_name(base, &["collections", "UserDict"]) {
            // Resolve the import where the base was evaluated, not in the calling method.
            let Some(parent) = sem.scopes.ancestor_ids(scope).nth(1) else {
                return false;
            };
            return checker.with_eval_scope(parent, || {
                checker.resolves_unambiguously_to_module(base, "collections")
            });
        }
        let binding = sem.binding(id);
        let BindingKind::ClassDefinition(next) = binding.kind else {
            return false;
        };
        let owner = &sem.scopes[binding.scope];
        if !base.is_name_expr()
            || owner.get(&head.id) != Some(id)
            || owner.shadowed_binding(id).is_some()
            || owner.uses_star_imports()
            || sem.rebinding_scopes(id).is_some()
            || checker.externally_rebound(binding.scope, &head.id)
        {
            return false;
        }
        scope = next;
    }
    false
}

fn first_parameter(method: &StmtFunctionDef) -> Option<&str> {
    let params = &method.parameters;
    let first = params.posonlyargs.first().or(params.args.first())?;
    Some(first.name().as_str())
}

fn only_forwards(sem: &SemanticModel<'_>, method: &StmtFunctionDef) -> bool {
    let Some(key) = forwarded_key(sem, method) else {
        return false;
    };
    // Popping the original spelling from a side index mutates state, unlike key.lower().
    method_call(key).is_none_or(|(attr, _)| attr.attr.as_str() != "pop")
}

fn forwarded_key<'a>(sem: &SemanticModel<'_>, method: &'a StmtFunctionDef) -> Option<&'a Expr> {
    let body = match method.body.as_slice() {
        [doc, rest @ ..] if is_docstring_stmt(doc) => rest,
        body => body,
    };
    let value = match body {
        [Stmt::Delete(delete)] => {
            let [Expr::Subscript(item)] = delete.targets.as_slice() else {
                return None;
            };
            let data = item.value.as_attribute_expr()?;
            return (data.attr.as_str() == "data"
                && is_name(&data.value, first_parameter(method)?))
            .then_some(&item.slice);
        }
        [Stmt::Expr(expr)] => expr.value.as_ref(),
        [Stmt::Return(ret)] => ret.value.as_deref()?,
        _ => return None,
    };
    let (attr, args) = method_call(value)?;
    let proxy = attr.value.as_call_expr()?;
    let ([key], []) = (args.args.as_ref(), args.keywords.as_ref()) else {
        return None;
    };
    (attr.attr.as_str() == "__delitem__"
        && proxy.arguments.is_empty()
        && sem.match_builtin_expr(&proxy.func, "super"))
    .then_some(key)
}
