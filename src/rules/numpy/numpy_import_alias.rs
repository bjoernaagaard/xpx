use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Identifier, Stmt, token::TokenKind};
use ruff_python_semantic::{Imported, ScopeKind};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/numpy-import-alias",
    name: "numpy-import-alias",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Use the conventional np alias for NumPy imports.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::Import(import) => {
            for alias in &import.names {
                if alias.name.as_str() == "numpy"
                    && let Some(old) = &alias.asname
                    && !matches!(old.as_str(), "np" | "xp")
                {
                    checker.report_full(
                        &RULE,
                        RULE.severity,
                        alias.range(),
                        "Use the conventional import numpy as np.",
                        rename(checker, old),
                    );
                }
            }
        }
        Stmt::ImportFrom(import)
            if import.level == 0
                && import
                    .module
                    .as_ref()
                    .is_some_and(|m| m.as_str() == "numpy")
                && import.names.iter().any(|a| a.name.as_str() == "*") =>
        {
            checker.report(&RULE,import.range(),"A NumPy wildcard import can shadow Python builtins. Import numpy as np and qualify each use.");
        }
        _ => {}
    }
}

fn rename(checker: &Checker<'_>, old: &Identifier) -> Option<Fix> {
    let semantic = checker.semantic();
    let scope = semantic.current_scope();
    if matches!(scope.kind, ScopeKind::Class(_))
        || semantic
            .current_scopes()
            .any(ruff_python_semantic::Scope::uses_star_imports)
        || !semantic.is_available("np")
    {
        return None;
    }
    let id = scope.get(old.as_str())?;
    let binding = semantic.binding(id);
    if binding.range() != old.range()
        || scope.get_all(old.as_str()).count() != 1
        || semantic.rebinding_scopes(id).is_some()
        || scope.bindings().any(|(_, other)| {
            other != id
                && semantic
                    .binding(other)
                    .as_any_import()
                    .is_some_and(|i| i.qualified_name().segments() == ["numpy"])
        })
    {
        return None;
    }
    // Require every occurrence to be accounted for. A string annotation, an
    // exported name, or an unresolved use must not retain the old spelling.
    let mut occurrences = 0;
    for token in checker.tokens() {
        match token.kind() {
            TokenKind::Identifier if checker.slice(token) == "np" => return None,
            TokenKind::Identifier if checker.slice(token) == old.as_str() => occurrences += 1,
            TokenKind::String if checker.slice(token).contains(old.as_str()) => return None,
            TokenKind::FStringStart | TokenKind::TStringStart => return None,
            _ => {}
        }
    }
    if occurrences != 1 + binding.references().count() {
        return None;
    }
    Some(Fix::safe_edits(
        Edit::range_replacement("np".into(), old.range()),
        binding
            .references()
            .map(|id| semantic.reference(id))
            .map(|r| Edit::range_replacement("np".into(), r.range())),
    ))
}
