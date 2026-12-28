use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_python_semantic::{BindingKind, Imported, ScopeId, ScopeKind};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::edits::ensure_from_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/setdefault-without-defaultdict",
    name: "setdefault-without-defaultdict",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use collections.defaultdict instead of dict.setdefault with a fresh container.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !call.arguments.keywords.is_empty() {
        return;
    }
    let [key, default] = call.arguments.args.as_ref() else {
        return;
    };
    if key.is_starred_expr() {
        return;
    }
    let Some(factory) = empty_container_factory(checker, default) else {
        return;
    };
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
    let message = format!(
        "{name} can be a defaultdict. Start it with collections.defaultdict(list), or with set or dict for another kind of value, and write {name}[{key_src}] in place of this setdefault call, which builds a new empty value on every pass."
    );
    let fix = defaultdict_fix(checker, call, name, binding_scope_id, key, factory);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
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
            Expr::Call(c) if c.arguments.is_empty() && checker.semantic().match_builtin_expr(&c.func, "dict")
        )
}

fn defaultdict_fix(
    checker: &Checker<'_>,
    call: &ExprCall,
    name: &str,
    binding_scope_id: ScopeId,
    key: &Expr,
    factory: &str,
) -> Option<Fix> {
    let sem = checker.semantic();
    if checker.indexer().comment_ranges().intersects(call.range()) {
        return None;
    }
    // Verify `factory` (list/dict/set) resolves to the builtin at the initializer's scope.
    let factory_is_builtin = sem
        .lookup_symbol_in_scope(factory, binding_scope_id, false)
        .binding_id()
        .is_none_or(|id| matches!(sem.binding(id).kind, BindingKind::Builtin));
    if !factory_is_builtin
        || sem.scopes[binding_scope_id].uses_star_imports()
        || sem.global_scope().uses_star_imports()
    {
        return None;
    }
    if let Some(id) = sem
        .lookup_symbol_in_scope("defaultdict", binding_scope_id, false)
        .binding_id()
    {
        let binding = sem.binding(id);
        if binding.as_any_import()?.qualified_name().segments() != ["collections", "defaultdict"]
            || sem.scopes[binding.scope].get_all("defaultdict").count() != 1
        {
            return None;
        }
    }

    let scope = &sem.scopes[binding_scope_id];
    let mut assign_bindings = scope
        .get_all(name)
        .filter(|&id| matches!(sem.binding(id).kind, BindingKind::Assignment));
    let binding_id = assign_bindings.next()?;
    if assign_bindings.next().is_some() {
        return None;
    }
    let binding = sem.binding(binding_id);

    // Only emit the initializer rewrite when this is the sole `setdefault` call on `name`.
    let ref_ranges: FxHashSet<TextRange> = binding
        .references()
        .map(|ref_id| sem.reference(ref_id).range())
        .collect();
    let scope_body: &[Stmt] = match scope.kind {
        ScopeKind::Module => checker.module_body(),
        ScopeKind::Function(func) => &func.body,
        _ => return None,
    };
    if count_setdefault_calls_on_refs(scope_body, &ref_ranges) != 1 {
        return None;
    }

    let init_stmt = binding.statement(sem)?;
    let (rhs_range, ann_dict_range) = init_ranges(init_stmt)?;

    let mut edits = Vec::new();
    edits.push(Edit::range_replacement(
        format!("defaultdict({factory})"),
        rhs_range,
    ));
    if let Some(dict_range) = ann_dict_range {
        edits.push(Edit::range_replacement(
            "defaultdict".to_owned(),
            dict_range,
        ));
    }
    if let Some(import_edit) = ensure_from_import(checker, "collections", "defaultdict") {
        edits.push(import_edit);
    }

    let replace_call = Edit::range_replacement(
        format!("{name}[{}]", super::render(checker, key)),
        call.range(),
    );
    Some(Fix::unsafe_edits(replace_call, edits))
}

fn count_setdefault_calls_on_refs(body: &[Stmt], ref_ranges: &FxHashSet<TextRange>) -> usize {
    struct SetdefaultCounter<'a> {
        ref_ranges: &'a FxHashSet<TextRange>,
        count: usize,
    }
    impl<'a> Visitor<'a> for SetdefaultCounter<'_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Call(call) = expr
                && let Expr::Attribute(attr) = call.func.as_ref()
                && attr.attr.as_str() == "setdefault"
                && let Expr::Name(receiver) = attr.value.as_ref()
                && self.ref_ranges.contains(&receiver.range())
            {
                self.count += 1;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut counter = SetdefaultCounter {
        ref_ranges,
        count: 0,
    };
    counter.visit_body(body);
    counter.count
}

fn init_ranges(stmt: &Stmt) -> Option<(TextRange, Option<TextRange>)> {
    match stmt {
        Stmt::Assign(assign) if assign.targets.len() == 1 => Some((assign.value.range(), None)),
        Stmt::AnnAssign(ann) => {
            let rhs = ann.value.as_deref()?;
            let ann_dict = match ann.annotation.as_ref() {
                Expr::Subscript(sub) if matches!(sub.value.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "dict" | "Dict")) => {
                    Some(sub.value.range())
                }
                _ => None,
            };
            Some((rhs.range(), ann_dict))
        }
        _ => None,
    }
}
