use ruff_python_ast::{Expr, ExprCall, Keyword, Operator, Stmt};
use ruff_python_semantic::{BindingKind, Scope, ScopeId};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::{is_scalar_literal, is_unconditional_in_scope};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{builtin_argument, is_name, is_unshadowed_builtin, unique_eager_binding};

use super::is_api;

pub static RULE: RuleMeta = RuleMeta {
    id: "dagster/env-var-in-configurable-resource",
    name: "env-var-in-configurable-resource",
    pack: Pack::Dagster,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Defer environment reads in Dagster resource definitions with `EnvVar`.",
};

const STRING_MESSAGE: &str = "For string fields, consider `EnvVar(...)` instead of `os.environ[...]` to keep secrets out of serialized resource config and read current values at execution. Check that validation can wait; missing variables will fail later.";
const INT_MESSAGE: &str = "For integer fields, consider `EnvVar.int(...)` instead of `int(os.environ[...])` to keep secrets out of serialized resource config and read current values at execution. Check that validation can wait; missing variables will fail later.";
const MAX_BINDINGS: usize = 256;

enum Resource {
    StringFields(&'static [&'static str]),
    Local(ScopeId),
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let dict = |key| call.arguments.find_keyword(key)?.value.as_dict_expr();
    let dagster = |name| is_api(checker, &call.func, &["dagster", name]);
    let resources = match (dict("resources"), dict("resource_defs")) {
        (Some(map), _) if dagster("Definitions") || dagster("materialize") => map,
        (_, Some(map)) if dagster("job") => map,
        _ => return,
    };
    let sem = checker.semantic();
    if sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.current_scopes().any(Scope::uses_star_imports)
    {
        return;
    }
    for item in &resources.items {
        let (Some(_), Expr::Call(ctor)) = (&item.key, &item.value) else {
            continue;
        };
        let Some(resource) = resource_target(checker, &ctor.func) else {
            continue;
        };
        for kw in &ctor.arguments.keywords {
            if let Some(message) = env_message(checker, &resource, kw) {
                checker.report(&RULE, kw.value.range(), message);
            }
        }
    }
}

// A plain client receives the variable name as a string, not its resolved value.
fn resource_target(checker: &Checker<'_>, func: &Expr) -> Option<Resource> {
    if is_api(checker, func, &["dagster", "FilesystemIOManager"]) {
        return Some(Resource::StringFields(&["base_dir"]));
    }
    if is_api(checker, func, &["dagster_msteams", "MSTeamsResource"]) {
        const TEAMS: &[&str] = &["hook_url", "http_proxy", "https_proxy"];
        return Some(Resource::StringFields(TEAMS));
    }
    func.as_name_expr()?;
    let sem = checker.semantic();
    let binding = sem.binding(unique_eager_binding(checker, func, None)?);
    let BindingKind::ClassDefinition(id) = binding.kind else {
        return None;
    };
    let class = binding.statement(sem)?.as_class_def_stmt()?;
    let [base] = class.bases() else { return None };
    if !binding.scope.is_global()
        || !class.keywords().is_empty()
        || !class.decorator_list.is_empty()
        || class.type_params.is_some()
        || !checker.with_eval_scope(binding.scope, || {
            is_api(checker, base, &["dagster", "ConfigurableResource"])
                || is_api(checker, base, &["dagster", "ConfigurableIOManager"])
        })
    {
        return None;
    }
    for (i, (name, bid)) in sem.scopes[id].all_bindings().enumerate() {
        if i >= MAX_BINDINGS || matches!(name, "__new__" | "__init__" | "model_post_init") {
            return None;
        }
        // Unknown decorators can register validators under local aliases.
        if let Some(Stmt::FunctionDef(f)) = sem.binding(bid).statement(sem)
            && let Some(d) = f.decorator_list.first()
        {
            let builtin = sem.resolve_builtin_symbol(&d.expression);
            if f.decorator_list.len() > 1
                || !matches!(builtin, Some("property" | "classmethod" | "staticmethod"))
            {
                return None;
            }
        }
    }
    Some(Resource::Local(id))
}

fn env_message(checker: &Checker<'_>, resource: &Resource, kw: &Keyword) -> Option<&'static str> {
    let field = kw.arg.as_deref()?;
    let (read, ty, message) = if let Expr::Call(call) = &kw.value {
        let arg = builtin_argument(checker, &kw.value, "int")?;
        if !is_unshadowed_builtin(checker, "int")
            || !(is_name(&call.func, "int") || is_api(checker, &call.func, &["builtins", "int"]))
        {
            return None;
        }
        (arg, "int", INT_MESSAGE)
    } else {
        (&kw.value, "str", STRING_MESSAGE)
    };
    let sub = read.as_subscript_expr()?;
    let key = sub.slice.as_string_literal_expr()?;
    if key.value.is_empty()
        || !sub.value.is_attribute_expr()
        || !is_api(checker, &sub.value, &["os", "environ"])
    {
        return None;
    }
    let supported = match resource {
        Resource::StringFields(fields) => ty == "str" && fields.contains(&field),
        Resource::Local(id) => {
            checker.with_eval_scope(*id, || matches_field(checker, *id, field, ty))
        }
    };
    supported.then_some(message)
}

fn matches_field(checker: &Checker<'_>, id: ScopeId, field: &str, ty: &str) -> bool {
    let sem = checker.semantic();
    let scope = &sem.scopes[id];
    let mut bindings = scope.get_all(field);
    let Some(stmt @ Stmt::AnnAssign(ann)) =
        bindings.next().and_then(|b| sem.binding(b).statement(sem))
    else {
        return false;
    };
    if bindings.next().is_some()
        || !is_unconditional_in_scope(checker, id, stmt)
        || !ann.simple
        || !is_name(&ann.target, field)
        || field.starts_with('_')
    {
        return false;
    }
    let scalar = match ann.annotation.as_ref() {
        Expr::BinOp(b) if b.op == Operator::BitOr && b.left.is_none_literal_expr() => &b.right,
        Expr::BinOp(b) if b.op == Operator::BitOr && b.right.is_none_literal_expr() => &b.left,
        Expr::Subscript(s)
            if expr_head_name(&s.value).is_some_and(|n| !scope.has(&n.id))
                && (is_api(checker, &s.value, &["typing", "Optional"])
                    || is_api(checker, &s.value, &["typing_extensions", "Optional"])) =>
        {
            &s.slice
        }
        _ => &ann.annotation,
    };
    let default = ann.value.as_deref();
    is_name(scalar, ty)
        && !scope.has(ty)
        && sem.has_builtin_binding_in_scope(ty, id)
        && !checker.externally_rebound(ScopeId::global(), ty)
        && default.is_none_or(|v| plain_default(checker, v))
}

fn plain_default(checker: &Checker<'_>, value: &Expr) -> bool {
    let Expr::Call(call) = value else {
        return is_scalar_literal(value);
    };
    let metadata = ["default", "description", "title", "examples", "deprecated"];
    let allowed = |kw: &Keyword| kw.arg.as_deref().is_some_and(|k| metadata.contains(&k));
    is_api(checker, &call.func, &["pydantic", "Field"])
        && call.arguments.args.is_empty()
        && call.arguments.keywords.iter().all(allowed)
}
