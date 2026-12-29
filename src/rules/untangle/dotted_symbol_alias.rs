use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "untangle/dotted-symbol-alias",
    name: "dotted-symbol-alias",
    pack: Pack::Untangle,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Import workspace symbols directly instead of assigning public aliases.",
};

#[cfg(feature = "typed")]
pub(crate) fn production_module(config: &crate::config::Config, path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| ext == "py")
        && path.file_name().is_some_and(|name| name != "__init__.py")
        && !crate::rules::pandas::is_test_path(
            config.relative_path(path).as_deref().unwrap_or(path),
        )
}

#[cfg(feature = "typed")]
pub fn check(checker: &mut crate::checker::Checker<'_>, assign: &ruff_python_ast::StmtAssign) {
    use crate::rules::python::symbol_alias::is_upper_constant;
    use ruff_python_ast::Expr;
    use ruff_python_semantic::Imported;

    let [Expr::Name(target)] = assign.targets.as_slice() else {
        return;
    };
    let Expr::Attribute(attr) = assign.value.as_ref() else {
        return;
    };
    let semantic = checker.semantic();
    if semantic.current_statement_parent().is_some()
        || target.id.starts_with('_')
        || is_upper_constant(&target.id)
        || semantic.current_scope().get_all(&target.id).count() != 1
        || !production_module(checker.config(), checker.path())
    {
        return;
    }
    let Some(binding) = crate::checker::expr_head_name(&attr.value)
        .and_then(|head| semantic.resolve_name(head))
        .map(|id| semantic.binding(id))
    else {
        return;
    };
    let Some(import) = binding.as_any_import() else {
        return;
    };
    let name = import.qualified_name();
    let Some(root) = name.segments().first() else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&attr.value, root)
        || !binding.statement(semantic).is_some_and(|stmt| {
            crate::edits::is_unconditional_in_scope(checker, binding.scope, stmt)
        })
    {
        return;
    }
    let Some(facts) = checker.facts() else { return };
    let Some(evidence) = facts.provider().workspace_symbol(attr) else {
        return;
    };
    let mut diagnostic = checker.diagnostic(&RULE, assign.range,
        "This module-level assignment re-aliases a symbol from another workspace module. Import and use the symbol directly from its defining module.");
    diagnostic.evidence.push(evidence);
    checker.emit(diagnostic);
}
