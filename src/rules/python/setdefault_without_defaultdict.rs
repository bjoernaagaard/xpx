use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_python_semantic::{ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/setdefault-without-defaultdict",
    name: "setdefault-without-defaultdict",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use collections.defaultdict instead of dict.setdefault with a fresh container.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !call.arguments.keywords.is_empty() {
        return;
    }
    let [key, default] = call.arguments.args.as_ref() else {
        return;
    };
    if key.is_starred_expr() || empty_container_factory(checker, default).is_none() {
        return;
    }
    let Expr::Name(dict_name) = attr.value.as_ref() else {
        return;
    };
    let sem = checker.semantic();
    let name = dict_name.id.as_str();
    let Some(resolved_id) = sem.resolve_name(dict_name) else {
        return;
    };
    let binding_scope_id = sem.binding(resolved_id).scope;
    if !matches!(
        sem.scopes[binding_scope_id].kind,
        ScopeKind::Function(_) | ScopeKind::Module
    ) || !only_comprehension_scopes_between(sem, sem.scope_id, binding_scope_id)
        || !checker.all_assignments_match(&attr.value, |e| is_empty_dict(checker, e))
    {
        return;
    }

    let key_src = checker.slice(key);
    let tail = if checker.in_loop() {
        ", which builds a new empty value on every pass"
    } else {
        ""
    };
    let message = format!(
        "{name} can be a defaultdict. Start it with collections.defaultdict(list), or with set or dict for another kind of value, and write {name}[{key_src}] in place of this setdefault call{tail} (convert to dict before returning if missing-key lookups should raise KeyError)."
    );
    checker.report(&RULE, call.range(), message);
}

fn only_comprehension_scopes_between(
    sem: &ruff_python_semantic::SemanticModel<'_>,
    current: ScopeId,
    target: ScopeId,
) -> bool {
    for sid in sem.scopes.ancestor_ids(current) {
        if sid == target {
            return true;
        }
        if !matches!(sem.scopes[sid].kind, ScopeKind::Generator { .. }) {
            return false;
        }
    }
    false
}

fn empty_container_factory(checker: &Checker<'_>, expr: &Expr) -> Option<&'static str> {
    match expr {
        Expr::List(list) if list.elts.is_empty() => Some("list"),
        Expr::Dict(dict) if dict.items.is_empty() => Some("dict"),
        Expr::Call(call) if call.arguments.is_empty() => {
            let sem = checker.semantic();
            if sem.match_builtin_expr(&call.func, "list") {
                Some("list")
            } else if sem.match_builtin_expr(&call.func, "set") {
                Some("set")
            } else if sem.match_builtin_expr(&call.func, "dict") {
                Some("dict")
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_empty_dict(checker: &Checker<'_>, value: &Expr) -> bool {
    matches!(value, Expr::Dict(d) if d.items.is_empty())
        || matches!(
            value,
            Expr::Call(c)
                if c.arguments.is_empty()
                    && checker.semantic().match_builtin_expr(&c.func, "dict")
        )
}
