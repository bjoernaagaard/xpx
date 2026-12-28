use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::{Alias, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/import-alias",
    name: "import-alias",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::Mixed,
    summary: "Use the original import name or a conventional module alias.",
};

const FROM_ALIAS: &str = "Renaming $NAME to $ALIAS on import gives one symbol two names and breaks plain-text search. Import $NAME under its real name or qualify it with its module.";
const MODULE_ALIAS: &str = "Aliasing $NAME as $ALIAS uses a non-standard module alias. Import $NAME without an alias so every file uses the same module name.";
const REEXPORT: &str = "Redundant re-export alias $SAME as $SAME outside __init__.py creates a second import path. Import $SAME from its defining module directly.";

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt) {
    let (aliases, from) = match stmt {
        Stmt::Import(i) => (&i.names, None),
        Stmt::ImportFrom(i) => (
            &i.names,
            Some(if i.level == 0 {
                i.module.as_deref().unwrap_or_default()
            } else {
                ""
            }),
        ),
        _ => return,
    };
    let mut pending = Vec::new();
    let mut rename_count = 0usize;
    let in_class_scope = matches!(checker.semantic().current_scope().kind, ScopeKind::Class(_));
    for alias in aliases {
        let Some((message, range, needs_rename)) =
            classify_alias(checker, stmt, alias, from, !in_class_scope)
        else {
            continue;
        };
        if needs_rename {
            rename_count += 1;
        }
        pending.push((alias, message, range));
    }
    let index = (rename_count > 1
        && !checker
            .semantic()
            .scopes
            .iter()
            .any(ruff_python_semantic::Scope::uses_star_imports))
    .then(|| super::TokenRenameIndex::build(checker));
    for (alias, message, range) in pending {
        let fix = unalias(checker, alias, index.as_ref());
        checker.report_full(&RULE, RULE.severity, range, message, fix);
    }
}

fn classify_alias(
    checker: &Checker<'_>,
    stmt: &Stmt,
    alias: &Alias,
    from: Option<&str>,
    scope_can_rename: bool,
) -> Option<(String, TextRange, bool)> {
    let asname = alias.asname.as_ref()?;
    let name = alias.name.as_str();
    let old = asname.as_str();
    let (message, range) = if old == name {
        if checker
            .path()
            .file_name()
            .is_some_and(|p| p == "__init__.py")
            || checker
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi"))
        {
            return None;
        }
        (REEXPORT.replace("$SAME", name), stmt.range())
    } else if let Some(module) = from {
        if matches!(
            (module, name, old),
            ("matplotlib", "pyplot", "plt")
                | ("plotly", "express", "px")
                | ("plotly", "graph_objects", "go")
                | ("plotly", "io", "pio")
                | ("hypothesis", "strategies", "st")
                | ("scipy", "special", "sc")
                | ("xml.etree", "ElementTree", "ET")
                | ("torch.nn", "functional", "F")
                | ("jax", "numpy", "jnp")
                | ("statsmodels", "api", "sm")
                | ("statsmodels.formula", "api", "smf")
                | ("polars", "selectors", "cs")
                | ("array_api_compat", "numpy", "xp")
        ) {
            return None;
        }
        (
            FROM_ALIAS.replace("$NAME", name).replace("$ALIAS", old),
            alias.range(),
        )
    } else {
        if name == "numpy"
            || matches!(
                (name, old),
                ("pandas", "pd")
                    | ("polars", "pl")
                    | ("polars.selectors", "cs")
                    | ("scipy", "sp")
                    | ("scipy.special", "sc")
                    | ("matplotlib", "mpl")
                    | ("matplotlib.pyplot", "plt")
                    | ("seaborn", "sns")
                    | ("plotly.express", "px")
                    | ("plotly.graph_objects", "go")
                    | ("plotly.io", "pio")
                    | ("cvxpy", "cp")
                    | ("lightgbm", "lgb")
                    | ("xgboost", "xgb")
                    | ("pymc", "pm")
                    | ("arviz", "az")
                    | ("pytensor.tensor", "pt")
                    | ("statsmodels.api", "sm")
                    | ("statsmodels.formula.api", "smf")
                    | ("category_encoders", "ce")
                    | ("hypothesis.strategies", "st")
                    | ("networkx", "nx")
                    | ("sqlalchemy", "sa")
                    | ("datetime", "dt")
                    | ("xml.etree.ElementTree", "ET")
                    | ("tensorflow", "tf")
                    | ("torch.nn", "nn")
                    | ("torch.nn.functional", "F")
                    | ("jax.numpy", "jnp")
            )
        {
            return None;
        }
        (
            MODULE_ALIAS.replace("$NAME", name).replace("$ALIAS", old),
            alias.range(),
        )
    };
    let suffix = TextRange::new(alias.name.end(), alias.end());
    let needs_rename = scope_can_rename
        && old != name
        && !name.contains('.')
        && !checker.indexer().comment_ranges().intersects(suffix)
        && alias_binding_eligible(checker, name, old, asname.range());
    Some((message, range, needs_rename))
}

fn alias_binding_eligible(
    checker: &Checker<'_>,
    name: &str,
    old: &str,
    old_range: TextRange,
) -> bool {
    let sem = checker.semantic();
    let scope = sem.current_scope();
    if !sem.is_available(name) || sem.has_builtin_binding(name) {
        return false;
    }
    scope.get(old).is_some_and(|id| {
        sem.binding(id).range() == old_range
            && scope.get_all(old).count() == 1
            && sem.rebinding_scopes(id).is_none()
    })
}

fn unalias(
    checker: &Checker<'_>,
    alias: &Alias,
    index: Option<&super::TokenRenameIndex<'_>>,
) -> Option<Fix> {
    let name = alias.name.as_str();
    let old = alias.asname.as_ref()?;
    let suffix = TextRange::new(alias.name.end(), alias.end());
    if checker.indexer().comment_ranges().intersects(suffix) {
        return None;
    }
    let remove = Edit::range_deletion(suffix);
    if name == old.as_str() {
        return Some(Fix::safe_edit(remove));
    }
    // Keep calling `super::rename_references` in the single-alias case so `src/rules/python/mod.rs`
    // stays untouched and warning-free under `-D dead-code`.
    let refs = match index {
        Some(index) => super::rename_references_with_index(
            checker,
            old.as_str(),
            old.range(),
            name,
            Some(alias.name.range()),
            Some(index),
        )?,
        None => super::rename_references(
            checker,
            old.as_str(),
            old.range(),
            name,
            Some(alias.name.range()),
        )?,
    };
    let fix = if matches!(checker.semantic().current_scope().kind, ScopeKind::Module) {
        Fix::unsafe_edits(remove, refs)
    } else {
        Fix::safe_edits(remove, refs)
    };
    Some(fix.isolate(IsolationLevel::Group(
        crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP,
    )))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ruff_python_parser::parse_module;

    use crate::checker::Checker;
    use crate::diagnostic::apply_fixes;
    use crate::registry::RuleSet;

    fn run(src: &str, path: &str) -> Vec<crate::diagnostic::Diagnostic> {
        let rules = RuleSet::from_selectors(&["python/import-alias".to_string()], &[])
            .expect("valid selector");
        let parsed = parse_module(src).expect("valid python");
        Checker::check_module(
            parsed.syntax(),
            parsed.tokens(),
            src,
            Path::new(path),
            &rules,
        )
    }

    #[test]
    fn multi_alias_reuses_token_index_and_preserves_safety_and_pyi_exemption() {
        // Module-level multi-alias import: renames are Unsafe (isolated per fix).
        let module_src =
            "from pkg import Alpha as a, Beta as b, Gamma as c\nres = a() + b() + c()\n";
        let diags = run(module_src, "example.py");
        assert_eq!(diags.len(), 3);
        assert_eq!(apply_fixes(module_src, &diags, false).1, 0);
        let (fixed_once, applied_once) = apply_fixes(module_src, &diags, true);
        assert_eq!(
            applied_once, 1,
            "isolation group applies one alias per pass"
        );
        assert!(fixed_once.contains("Alpha, Beta as b"), "{fixed_once}");

        // Function-local multi-alias import: renames are Safe and rewrite references.
        let local_src =
            "def f():\n    from pkg import Alpha as a, Beta as b\n    return a() + b()\n";
        let local_diags = run(local_src, "example.py");
        assert_eq!(local_diags.len(), 2);
        let (fixed_local, applied_local) = apply_fixes(local_src, &local_diags, false);
        assert_eq!(applied_local, 1);
        assert!(fixed_local.contains("Alpha, Beta as b"), "{fixed_local}");
        assert!(
            fixed_local.contains("return Alpha() + b()"),
            "{fixed_local}"
        );
        let second_diags = run(&fixed_local, "example.py");
        assert_eq!(second_diags.len(), 1);
        let (fixed_second, applied_second) = apply_fixes(&fixed_local, &second_diags, false);
        assert_eq!(applied_second, 1);
        assert!(
            fixed_second.contains("from pkg import Alpha, Beta"),
            "{fixed_second}"
        );
        assert!(
            fixed_second.contains("return Alpha() + Beta()"),
            "{fixed_second}"
        );

        // `.pyi` stub re-exports remain exempt while non-identical aliases still flag.
        let stub_src = "from pkg import Alpha as Alpha, Beta as b\n";
        let stub_diags = run(stub_src, "pkg.pyi");
        assert_eq!(stub_diags.len(), 1);
        assert_eq!(&stub_src[stub_diags[0].range], "Beta as b");

        // Dotted multi-alias imports are not rename-eligible and withhold fixes.
        let dotted_src = "import foo.bar as a, baz.qux as b\n";
        let dotted_diags = run(dotted_src, "example.py");
        assert_eq!(dotted_diags.len(), 2);
        assert!(dotted_diags.iter().all(|d| d.fix.is_none()));
    }
}
