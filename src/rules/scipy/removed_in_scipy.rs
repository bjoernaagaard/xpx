use ruff_diagnostics::{Applicability, Edit, Fix};
use ruff_python_ast::{Alias, Expr, ExprAttribute, Stmt, StmtImportFrom};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;

use super::removed_members::{Change, removed_member};
use super::{has_comment, in_compat_code};
use crate::checker::Checker;
use crate::edits::{ImportTarget, resolve_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/removed-in-scipy",
    name: "removed-in-scipy",
    pack: Pack::Scipy,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace functions, modules and NumPy names removed from SciPy.",
};

const MISC_MODULE: &str = "scipy.misc is empty on SciPy 1.18.1, and importing it warns with \
     DeprecationWarning. Import comb, factorial and logsumexp from scipy.special, and face, \
     ascent and electrocardiogram from scipy.datasets.";

pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    // Assigning a name to the module still works. An augmented assignment reads it first.
    if attr.ctx.is_store() && !matches!(checker.semantic().current_statement(), Stmt::AugAssign(_))
    {
        return;
    }
    let Some(module) = checker.semantic().resolve_qualified_name(&attr.value) else {
        return;
    };
    let ["scipy", path @ ..] = module.segments() else {
        return;
    };
    let name = attr.attr.as_str();
    let Some(change) = removed_member(path, name) else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&attr.value, "scipy") || in_compat_code(checker) {
        return;
    }
    let message = attribute_message(change, path, checker.slice(&*attr.value), name);
    let fix = attribute_fix(checker, attr, path, change);
    checker.report_full(&RULE, RULE.severity, attr.range(), message, fix);
}

fn attribute_message(change: Change, path: &[&str], object: &str, name: &str) -> String {
    let removed = match path {
        ["misc"] => {
            format!(
                "scipy.misc is empty on SciPy 1.18.1, so {object}.{name} raises AttributeError."
            )
        }
        [] => format!(
            "{object}.{name} was removed from the scipy namespace and raises AttributeError on \
             SciPy 1.18.1."
        ),
        ["interpolate"] => format!(
            "{object}.{name} was removed from SciPy and raises NotImplementedError when called on \
             SciPy 1.18.1."
        ),
        _ => format!(
            "{object}.{name} was removed from SciPy and raises AttributeError on SciPy 1.18.1."
        ),
    };
    match change {
        Change::Renamed { new, .. } => format!("{removed} Write {object}.{new}."),
        Change::Moved { submodule, .. } => format!(
            "{object}.{name} is no longer in scipy.{} and raises AttributeError on SciPy 1.18.1. \
             Write {object}.{submodule}.{name}.",
            path.join(".")
        ),
        Change::Reexported { .. } => format!(
            "SciPy no longer re-exports NumPy, so {object}.{name} raises AttributeError on SciPy \
             1.18.1. Write np.{name}."
        ),
        Change::Replaced { hint, .. }
        | Change::Sibling { hint, .. }
        | Change::Numpy { hint, .. }
        | Change::Manual(hint) => format!("{removed} {hint}"),
    }
}

fn attribute_fix(
    checker: &Checker<'_>,
    attr: &ExprAttribute,
    path: &[&str],
    change: Change,
) -> Option<Fix> {
    if !attr.ctx.is_load() {
        return None;
    }
    let rename = |new: &str| Edit::range_replacement(new.to_owned(), attr.attr.range());
    match change {
        Change::Renamed { new, safety } => {
            let safety = if path == ["integrate"] {
                integrate_rename_safety(checker, attr, safety)?
            } else {
                safety
            };
            Some(Fix::applicable_edit(rename(new), safety))
        }
        Change::Moved {
            submodule, safety, ..
        } => Some(Fix::applicable_edit(
            Edit::insertion(format!("{submodule}."), attr.attr.start()),
            safety,
        )),
        Change::Replaced { new, .. } => Some(Fix::unsafe_edit(rename(new))),
        Change::Sibling { module, new, .. } => {
            // A bare module name such as `misc` gives no path to the sibling module.
            let Expr::Attribute(old_module) = &*attr.value else {
                return None;
            };
            let sibling = Edit::range_replacement(module.to_owned(), old_module.attr.range());
            Some(Fix::unsafe_edits(sibling, [rename(new)]))
        }
        Change::Numpy { namespace, .. } => {
            numpy_fix(checker, attr, namespace, Applicability::Unsafe)
        }
        Change::Reexported { safety, .. } => numpy_fix(checker, attr, "", safety),
        Change::Manual(_) => None,
    }
}

fn numpy_fix(
    checker: &Checker<'_>,
    attr: &ExprAttribute,
    namespace: &str,
    safety: Applicability,
) -> Option<Fix> {
    if has_comment(checker, &*attr.value) {
        return None;
    }
    let (numpy, import) = resolve_import(
        checker,
        ImportTarget::Module {
            module: "numpy",
            alias: "np",
        },
        attr.start(),
    )?;
    let edit = Edit::range_replacement(format!("{numpy}{namespace}"), attr.value.range());
    Some(Fix::applicable_edits(edit, import.edit, safety).isolate(import.isolation))
}

pub fn check_import(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::Import(import) => {
            for alias in &import.names {
                if is_misc_module(alias.name.as_str()) && !in_compat_code(checker) {
                    checker.report(&RULE, alias.name.range(), MISC_MODULE);
                }
            }
        }
        Stmt::ImportFrom(import) if import.level == 0 => check_import_from(checker, stmt, import),
        _ => {}
    }
}

fn is_misc_module(module: &str) -> bool {
    module == "scipy.misc" || module.starts_with("scipy.misc.")
}

fn check_import_from(checker: &mut Checker<'_>, stmt: &Stmt, import: &StmtImportFrom) {
    let Some(module) = &import.module else {
        return;
    };
    let mut segments = module.as_str().split('.');
    if segments.next() != Some("scipy") || in_compat_code(checker) {
        return;
    }
    if is_misc_module(module.as_str()) {
        checker.report(&RULE, module.range(), MISC_MODULE);
        return;
    }
    let path: Vec<&str> = segments.collect();
    let changes: Vec<(&Alias, Change)> = import
        .names
        .iter()
        .filter_map(|alias| Some((alias, removed_member(&path, alias.name.as_str())?)))
        .collect();
    let mut move_fix = move_import(checker, stmt, import, &path, &changes);
    for (alias, change) in changes {
        let fix = match change {
            Change::Renamed { new, safety } => Some(rename_import(alias, new, safety)),
            Change::Replaced { new, .. } if !new.contains('.') => {
                Some(rename_import(alias, new, Applicability::Unsafe))
            }
            Change::Moved { .. } | Change::Reexported { .. } => move_fix.take(),
            _ => None,
        };
        let message = import_message(change, module.as_str(), alias.name.as_str());
        checker.report_full(&RULE, RULE.severity, alias.name.range(), message, fix);
    }
    if path.is_empty() {
        for alias in import.names.iter().filter(|a| a.name.as_str() == "misc") {
            checker.report(&RULE, alias.name.range(), MISC_MODULE);
        }
    }
}

fn import_message(change: Change, module: &str, name: &str) -> String {
    let removed = match module {
        "scipy" => format!(
            "scipy.{name} was removed from the scipy namespace, so this import raises ImportError \
             on SciPy 1.18.1."
        ),
        "scipy.interpolate" => format!(
            "{module}.{name} was removed from SciPy, so every call raises NotImplementedError on \
             SciPy 1.18.1."
        ),
        _ => format!(
            "{module}.{name} was removed from SciPy, so this import raises ImportError on SciPy \
             1.18.1."
        ),
    };
    match change {
        Change::Renamed { new, .. } => format!("{removed} Import {new}."),
        Change::Moved { submodule, .. } => format!(
            "{module}.{name} is no longer in {module}, so this import raises ImportError on SciPy \
             1.18.1. Import it from {module}.{submodule}."
        ),
        Change::Reexported { .. } => format!(
            "SciPy no longer re-exports NumPy, so importing {name} from scipy raises ImportError \
             on SciPy 1.18.1. Import it from numpy."
        ),
        Change::Replaced { hint, .. }
        | Change::Sibling { hint, .. }
        | Change::Numpy { hint, .. }
        | Change::Manual(hint) => format!("{removed} {hint}"),
    }
}

// The import keeps the name that the rest of the file uses.
fn rename_import(alias: &Alias, new: &str, safety: Applicability) -> Fix {
    let content = if alias.asname.is_some() {
        new.to_owned()
    } else {
        format!("{new} as {}", alias.name)
    };
    Fix::applicable_edit(Edit::range_replacement(content, alias.name.range()), safety)
}

/// Import every moved name of `import` from its new module, and leave the other names in place.
fn move_import(
    checker: &Checker<'_>,
    stmt: &Stmt,
    import: &StmtImportFrom,
    path: &[&str],
    changes: &[(&Alias, Change)],
) -> Option<Fix> {
    let module = import.module.as_ref()?;
    // The moved names of one module all have the same new module.
    let target = changes.iter().find_map(|(_, change)| match change {
        Change::Moved { submodule, .. } => Some(format!("{module}.{submodule}")),
        Change::Reexported { .. } => Some("numpy".to_owned()),
        _ => None,
    })?;
    let (moved, kept): (Vec<&Alias>, Vec<&Alias>) = import.names.iter().partition(|alias| {
        matches!(
            removed_member(path, &alias.name),
            Some(Change::Moved { .. } | Change::Reexported { .. })
        )
    });
    if moved.is_empty() {
        return None;
    }
    if kept.is_empty() {
        return Some(Fix::unsafe_edit(Edit::range_replacement(
            target,
            module.range(),
        )));
    }
    // Two imports of one name would swap which of them wins.
    let rebinds = kept
        .iter()
        .any(|k| moved.iter().any(|m| bound_name(k) == bound_name(m)));
    if rebinds || has_comment(checker, stmt) {
        return None;
    }
    let source = checker.source();
    let separator = match indentation_at_offset(stmt.start(), source) {
        Some(indentation)
            if checker
                .indexer()
                .preceded_by_continuations(stmt.start(), source)
                .is_none() =>
        {
            format!("{}{indentation}", checker.stylist().line_ending().as_str())
        }
        _ => "; ".to_owned(),
    };
    Some(Fix::unsafe_edit(Edit::range_replacement(
        format!(
            "from {module} import {}{separator}from {target} import {}",
            join_aliases(checker, &kept),
            join_aliases(checker, &moved),
        ),
        stmt.range(),
    )))
}

fn bound_name(alias: &Alias) -> &str {
    alias.asname.as_ref().unwrap_or(&alias.name).as_str()
}

fn join_aliases(checker: &Checker<'_>, aliases: &[&Alias]) -> String {
    let names: Vec<&str> = aliases.iter().map(|alias| checker.slice(*alias)).collect();
    names.join(", ")
}

fn integrate_rename_safety(
    checker: &Checker<'_>,
    attr: &ExprAttribute,
    safety: Applicability,
) -> Option<Applicability> {
    let Some(Expr::Call(call)) = checker.semantic().current_expression_parent() else {
        return Some(safety);
    };
    if call.func.range() != attr.range() {
        return Some(safety);
    }
    let args = &call.arguments;
    match attr.attr.as_str() {
        "simps" => (args.args.len() <= 1
            && !args.args.iter().any(Expr::is_starred_expr)
            && !args.keywords.iter().any(|kw| kw.arg.is_none())
            && args.find_keyword("even").is_none())
        .then_some(Applicability::Safe),
        "cumtrapz"
            if args.find_keyword("initial").is_some_and(|kw| {
                !kw.value.is_none_literal_expr() && checker.slice(&kw.value) != "0"
            }) =>
        {
            None
        }
        _ => Some(safety),
    }
}
