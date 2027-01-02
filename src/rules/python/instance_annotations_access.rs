use ruff_python_ast::{
    Expr, ExprCall, ExprName, Stmt, StmtClassDef, StmtFunctionDef,
    helpers::{any_over_body, any_over_stmt, map_subscript},
};
use ruff_python_semantic::{
    BindingKind, Scope, ScopeId, SemanticModel,
    analyze::{
        class::{IsMetaclass, is_metaclass, iter_super_class},
        function_type::{FunctionType, classify},
        typing::find_binding_value,
    },
};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{in_raises_context, last_identifier};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/instance-annotations-access",
    name: "instance-annotations-access",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Read class annotations from the class instead of an instance on Python 3.14+.",
};

const ANNOTATIONS: &str = "__annotations__";
const LOAD: &str = "raise AttributeError or return inherited data";

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    let [Expr::Name(receiver), Expr::StringLiteral(name), rest @ ..] = &*call.arguments.args else {
        return;
    };
    if name.value.to_str() != ANNOTATIONS || !call.arguments.keywords.is_empty() {
        return;
    }
    let get = super::is_builtin(checker, &call.func, "getattr");
    let has = super::is_builtin(checker, &call.func, "hasattr");
    let effect = match rest {
        [] if has => "return False or detect only inherited data",
        [] if get => LOAD,
        [default] if get && !default.is_starred_expr() => {
            "return the supplied default or inherited data"
        }
        _ => return,
    };
    check(checker, receiver, call.range(), Some(effect));
}

pub fn check(checker: &mut Checker<'_>, obj: &ExprName, range: TextRange, probe: Option<&str>) {
    let sem = checker.semantic();
    if obj.id == "self"
        && !sem.future_annotations_or_stub()
        && let Some(class) = instance_class(sem, obj)
        && !in_raises_context(checker)
        && !super::in_try_body(checker, range, "AttributeError")
        && !super::version_guarded(checker, range, super::VersionGuard::Before314)
        && !supplies_annotations(checker, class)
    {
        let (severity, effect) = match probe {
            Some(effect) => (Severity::Warning, effect),
            None => (Severity::Error, LOAD),
        };
        let message = format!(
            "Python 3.14 instances no longer see class annotations, so this can {effect}. Read `type(self).__annotations__` for the class's own names, `typing.get_type_hints(type(self))` to include bases, or `dataclasses.fields(self)` in a dataclass."
        );
        checker.report_full(&RULE, severity, range, message, None);
    }
}

fn instance_class<'a>(sem: &SemanticModel<'a>, receiver: &ExprName) -> Option<&'a StmtClassDef> {
    let binding = sem.binding(sem.resolve_name(receiver)?);
    let method = sem.scopes[binding.scope].kind.as_function()?;
    let parent = &sem.scopes[sem.scopes.ancestor_ids(binding.scope).nth(1)?];
    (binding.kind.is_argument()
        && first_parameter(method) == Some(binding.range())
        && instance_method(sem, parent, method))
    .then_some(*parent.kind.as_class()?)
}

fn first_parameter(method: &StmtFunctionDef) -> Option<TextRange> {
    let params = &method.parameters;
    let first = params.posonlyargs.first().or(params.args.first())?;
    Some(first.name().range())
}

fn instance_method(sem: &SemanticModel<'_>, scope: &Scope<'_>, method: &StmtFunctionDef) -> bool {
    let decorators = &method.decorator_list;
    matches!(classify(&method.name, decorators, scope, sem, &[], &[]), FunctionType::Method)
        && !decorators.iter().any(|d| matches!(&d.expression, Expr::Name(n)
            if matches!(n.id.as_str(), "staticmethod" | "classmethod") && sem.resolve_name(n).is_none()))
}

fn supplies_annotations(checker: &Checker<'_>, class: &StmtClassDef) -> bool {
    let sem = checker.semantic();
    if is_metaclass(class, sem) == IsMetaclass::Yes {
        return true;
    }
    let mut inherits_init = true;
    let mut explicit = Vec::new();
    for base in iter_super_class(class, sem) {
        let Some(id) = checker.scope_id_for_range(base.range()) else {
            continue;
        };
        let scope = &sem.scopes[id];
        if base.bases().iter().any(|e| {
            let name = map_subscript(e);
            let meta = |s: &str| s.ends_with("Meta") || s == "type";
            let qualified = sem.resolve_qualified_name(name);
            last_identifier(name).is_some_and(meta)
                || qualified.is_some_and(|q| q.segments().last().copied().is_some_and(meta))
        }) || scope.has("__getattr__")
            || scope.has("__getattribute__")
        {
            return true;
        }
        // Conditional definitions in this class all share the same inheritance decision.
        let check_init = inherits_init || explicit.contains(&id);
        inherits_init &= !scope.has("__init__");
        for (name, bid) in scope.all_bindings() {
            let binding = sem.binding(bid);
            if name == ANNOTATIONS
                && !binding.kind.is_annotation()
                && !binding.kind.is_deletion()
                && (class.range() == base.range()
                    || binding.kind.is_function_definition()
                    || find_binding_value(binding, sem).is_some_and(|e| is_descriptor(sem, e)))
            {
                return true;
            }
            let Some(Stmt::FunctionDef(method)) = binding.statement(sem) else {
                continue;
            };
            if name == "__init__" {
                if !check_init {
                    continue;
                }
                // A direct B.__init__(self) is independent of whether A calls super().
                any_over_body(&method.body, |e| {
                    if let Expr::Call(call) = e
                        && let Expr::Attribute(attr) = &*call.func
                        && attr.attr.as_str() == "__init__"
                    {
                        if is_super(&attr.value) {
                            inherits_init = true;
                        } else if matches!(call.arguments.args.first(), Some(Expr::Name(n)) if n.id == "self")
                            && let Some(init) = initializer_scope(checker, &attr.value)
                        {
                            explicit.push(init);
                        }
                    }
                    false
                });
            }
            if (name == "__new__" || instance_method(sem, scope, method))
                && stores_annotations(sem, method)
            {
                return true;
            }
        }
    }
    false
}

// A named base can inherit its initializer. Stop at the first override, even if it stores nothing.
fn initializer_scope(checker: &Checker<'_>, owner: &Expr) -> Option<ScopeId> {
    let sem = checker.semantic();
    let binding = sem.binding(sem.lookup_attribute(owner)?);
    let scope = *binding.kind.as_class_definition()?;
    let class = sem.scopes[scope].kind.as_class()?;
    iter_super_class(class, sem).find_map(|ancestor| {
        let scope = checker.scope_id_for_range(ancestor.range())?;
        sem.scopes[scope].has("__init__").then_some(scope)
    })
}

fn is_descriptor(sem: &SemanticModel<'_>, value: &Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    sem.match_builtin_expr(&call.func, "property") || sem.lookup_attribute(&call.func).is_some_and(|id| {
        matches!(sem.binding(id).kind, BindingKind::ClassDefinition(scope) if sem.scopes[scope].has("__get__"))
    })
}

fn is_super(expr: &Expr) -> bool {
    matches!(expr, Expr::Call(c) if last_identifier(&c.func) == Some("super"))
}

fn stores_annotations(sem: &SemanticModel<'_>, method: &StmtFunctionDef) -> bool {
    let is_new = method.name.as_str() == "__new__";
    let receiver = |e: &Expr| {
        let Some(id) = e.as_name_expr().and_then(|n| sem.resolve_name(n)) else {
            return false;
        };
        let binding = sem.binding(id);
        if !is_new {
            return Some(binding.range()) == first_parameter(method);
        }
        !binding.kind.is_argument() && binding.references().any(|r| {
            let reference = sem.reference(r);
            let Some(node) = reference.expression_id() else { return false };
            matches!(sem.statement(node), Stmt::Return(ret) if ret.value.as_ref().is_some_and(|v| v.range() == reference.range()))
        })
    };
    let key = |e: &Expr| matches!(e, Expr::StringLiteral(s) if s.value.to_str() == ANNOTATIONS);
    let dict = |e: &Expr| matches!(e, Expr::Attribute(a) if a.attr.as_str() == "__dict__" && receiver(&a.value));
    method.body.iter().any(|stmt| {
        if matches!(stmt, Stmt::AnnAssign(a) if a.value.is_none()) { return false; }
        any_over_stmt(stmt, |expr| match expr {
            Expr::Attribute(a) => a.ctx.is_store() && a.attr.as_str() == ANNOTATIONS && receiver(&a.value),
            Expr::Subscript(s) => s.ctx.is_store() && key(&s.slice) && dict(&s.value),
            Expr::Call(c) => {
                let owner = c.func.as_attribute_expr().map(|a| a.value.as_ref());
                match (last_identifier(&c.func), &*c.arguments.args) {
                    (Some("setattr" | "__setattr__"), [obj, name, _]) => key(name) && receiver(obj),
                    (Some("__setattr__"), [name, _]) => key(name) && owner.is_some_and(|o| receiver(o) || (!is_new && is_super(o))),
                    (Some("setdefault"), [name, ..]) => key(name) && owner.is_some_and(dict),
                    (Some("update"), args) => owner.is_some_and(dict) && (c.arguments.find_keyword(ANNOTATIONS).is_some()
                        || matches!(args.first(), Some(Expr::Dict(d)) if d.items.iter().any(|i| i.key.as_ref().is_some_and(key)))),
                    _ => false,
                }
            }
            _ => false,
        })
    })
}
