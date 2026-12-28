use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Alias, Stmt, token::TokenKind};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/import-alias",
    name: "import-alias",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::Safe,
    summary: "Use the original import name or a conventional module alias.",
};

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
    for alias in aliases {
        let Some(old) = &alias.asname else { continue };
        let name = alias.name.as_str();
        let old = old.as_str();
        let (message, range) = if old == name {
            if checker
                .path()
                .file_name()
                .is_some_and(|p| p == "__init__.py")
            {
                continue;
            }
            ("Redundant re-export alias $SAME as $SAME outside __init__.py creates a second import path. Import $SAME from its defining module directly.".replace("$SAME",name),stmt.range())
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
                continue;
            }
            ("Renaming $NAME to $ALIAS on import gives one symbol two names and breaks plain-text search. Import $NAME under its real name or qualify it with its module.".replace("$NAME",name).replace("$ALIAS",old),alias.range())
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
                continue;
            }
            ("Aliasing $NAME as $ALIAS uses a non-standard module alias. Import $NAME without an alias so every file uses the same module name.".replace("$NAME",name).replace("$ALIAS",old),alias.range())
        };
        checker.report_full(
            &RULE,
            RULE.severity,
            range,
            message,
            unalias(checker, alias),
        );
    }
}

fn unalias(checker: &Checker<'_>, alias: &Alias) -> Option<Fix> {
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
    let sem = checker.semantic();
    let scope = sem.current_scope();
    if name.contains('.')
        || matches!(scope.kind, ScopeKind::Class(_))
        || !sem.is_available(name)
        || sem.has_builtin_binding(name)
        || sem
            .scopes
            .iter()
            .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let id = scope.get(old.as_str())?;
    let binding = sem.binding(id);
    if binding.range() != old.range()
        || scope.get_all(old.as_str()).count() != 1
        || sem.rebinding_scopes(id).is_some()
    {
        return None;
    }
    // A reference in another scope could capture an existing binding. Refuse
    // string annotations, exports and spellings the resolver cannot account for.
    let mut uses = 0;
    for token in checker.tokens() {
        match token.kind() {
            TokenKind::Identifier
                if checker.slice(token) == name && token.range() != alias.name.range() =>
            {
                return None;
            }
            TokenKind::Identifier if checker.slice(token) == old.as_str() => uses += 1,
            TokenKind::String if checker.slice(token).contains(old.as_str()) => return None,
            TokenKind::FStringStart | TokenKind::TStringStart => return None,
            _ => {}
        }
    }
    if uses != binding.references().count() + 1 {
        return None;
    }
    Some(Fix::safe_edits(
        remove,
        binding
            .references()
            .map(|r| Edit::range_replacement(name.to_owned(), sem.reference(r).range())),
    ))
}
