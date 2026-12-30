use crate::checker::Checker;
use crate::edits::NUMPY_IMPORT_ALIAS_RULE_ID;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::{Identifier, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: NUMPY_IMPORT_ALIAS_RULE_ID,
    name: "numpy-import-alias",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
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
    let edits = checker.alias_renames().edits(checker, old, "np")?;
    let first = Edit::range_replacement("np".into(), old.range());
    let fix = if matches!(checker.semantic().current_scope().kind, ScopeKind::Module) {
        Fix::unsafe_edits(first, edits)
    } else {
        Fix::safe_edits(first, edits)
    };
    Some(fix.isolate(IsolationLevel::Group(
        crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP,
    )))
}
