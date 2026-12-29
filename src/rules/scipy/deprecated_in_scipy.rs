use ruff_diagnostics::{Applicability, Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Alias, Expr, ExprAttribute, ExprCall, Identifier, Stmt, StmtImportFrom};
use ruff_text_size::{Ranged, TextRange};

use super::private_modules::{PrivateModule, PublicName};
use super::{has_comment, in_compat_code};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/deprecated-in-scipy",
    name: "deprecated-in-scipy",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace private modules and functions that SciPy deprecated.",
};

const PRIVATE_SINCE: &str = "1.8";
const ODR: &str = "scipy.odr is deprecated since SciPy 1.17.0, warns with DeprecationWarning when \
     imported, and goes away in 1.19.0. Use the odrpack package from PyPI, as SciPy says.";
const WARNS_WHEN_CALLED: &str =
    "is deprecated since SciPy 1.18.0 and warns with DeprecationWarning when called.";
const FIND_SIMPLEX: &str = "Write tri.find_simplex(xi), which is what tsearch returns.";

pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    // A write to the module does not warn.
    if !attr.ctx.is_load() {
        return;
    }
    let Some(module) = checker.semantic().resolve_qualified_name(&attr.value) else {
        return;
    };
    let ["scipy", path @ ..] = module.segments() else {
        return;
    };
    let Some((since, message, fix)) =
        private_member(checker, attr, path).or_else(|| deprecated_member(checker, attr, path))
    else {
        return;
    };
    if checker.resolves_unambiguously_to_module(&attr.value, "scipy") && !in_compat_code(checker) {
        checker.report_full(RULE.since(since), RULE.severity, attr.range(), message, fix);
    }
}

fn private_member(
    checker: &Checker<'_>,
    attr: &ExprAttribute,
    path: &[&str],
) -> Option<(&'static str, String, Option<Fix>)> {
    // A module imported by name is reported at its import.
    let Expr::Attribute(module) = &*attr.value else {
        return None;
    };
    let private = PrivateModule::find(path)?;
    let public = private.public_path();
    let (object, name) = (checker.slice(module), attr.attr.as_str());
    let Some(public_name) = private.public_name(name) else {
        let message = format!(
            "{object} is a private module that SciPy deprecated, so {object}.{name} warns with \
             DeprecationWarning or raises AttributeError on SciPy 1.18.1. Import the public names \
             from scipy.{public}."
        );
        return Some((PRIVATE_SINCE, message, None));
    };
    let parent = checker.slice(&*module.value);
    let (replacement, edit) = if public == "stats.mstats" {
        let edit = Edit::range_replacement("mstats".to_owned(), module.attr.range());
        (format!("{parent}.mstats.{name}"), Some(edit))
    } else {
        // Parentheses or a comment before the dot do not belong to the private module.
        let dot = TextRange::new(module.value.end(), module.attr.start());
        let edit = (checker.slice(dot) == ".")
            .then(|| Edit::range_deletion(TextRange::new(dot.start(), module.attr.end())));
        (format!("{parent}.{name}"), edit)
    };
    let message = format!(
        "{object} is a private module that SciPy deprecated, and {object}.{name} warns with \
         DeprecationWarning on SciPy 1.18.1. Write {replacement}, which is the same object."
    );
    let fix = edit.map(|edit| Fix::applicable_edit(edit, move_safety(public_name)));
    Some((PRIVATE_SINCE, message, fix))
}

fn move_safety(public_name: PublicName) -> Applicability {
    match public_name {
        PublicName::SameObject => Applicability::Safe,
        PublicName::NewlyPublic => Applicability::Unsafe,
    }
}

fn deprecated_member(
    checker: &Checker<'_>,
    attr: &ExprAttribute,
    path: &[&str],
) -> Option<(&'static str, String, Option<Fix>)> {
    let (object, name) = (checker.slice(&*attr.value), attr.attr.as_str());
    match (path, name) {
        ([], "odr") => Some(("1.17", ODR.to_owned(), None)),
        (["cluster", "vq"], "py_vq") => Some((
            "1.18",
            format!(
                "{object}.py_vq {WARNS_WHEN_CALLED} Write {object}.vq, which takes the same \
                 arguments."
            ),
            // `vq` returns int32 codes where `py_vq` returned int64.
            Some(Fix::unsafe_edit(Edit::range_replacement(
                "vq".to_owned(),
                attr.attr.range(),
            ))),
        )),
        _ => {
            let hint = manual_replacement(path, name)?;
            Some((
                "1.18",
                format!("{object}.{name} {WARNS_WHEN_CALLED} {hint}"),
                None,
            ))
        }
    }
}

/// Describe the replacement of a deprecated function that takes other arguments.
fn manual_replacement(path: &[&str], name: &str) -> Option<&'static str> {
    Some(match (path, name) {
        (["spatial"], "minkowski_distance") => {
            "SciPy points to scipy.spatial.distance.minkowski for a pair of vectors, or \
             scipy.spatial.distance.cdist with metric=\"minkowski\" for rows."
        }
        (["spatial"], "minkowski_distance_p") => {
            "SciPy points to scipy.spatial.distance.minkowski, raised to the power p."
        }
        (["spatial"], "distance_matrix") => "SciPy points to scipy.spatial.distance.cdist.",
        (["interpolate"], "lagrange") => {
            "SciPy points to scipy.interpolate.BarycentricInterpolator."
        }
        (["interpolate"], "pade") => "SciPy points to mpmath.pade.",
        (["interpolate"], "approximate_taylor_polynomial") => {
            "Its docstring shows the replacement, an FFT of f on the roots of unity."
        }
        _ => return None,
    })
}

pub fn check_tsearch(checker: &mut Checker<'_>, call: &ExprCall) {
    let Expr::Attribute(func) = &*call.func else {
        return;
    };
    if func.attr.as_str() != "tsearch"
        || checker
            .semantic()
            .resolve_qualified_name(&call.func)
            .is_none_or(|name| name.segments() != ["scipy", "spatial", "tsearch"])
        || !checker.resolves_unambiguously_to_module(&call.func, "scipy")
        || in_compat_code(checker)
    {
        return;
    }
    let deprecated = format!(
        "{}.tsearch is deprecated since SciPy 1.18.0 and warns with DeprecationWarning.",
        checker.slice(&*func.value)
    );
    match find_simplex_call(checker, call) {
        Some(replacement) => {
            let idx = usize::from(call.start());
            let prev_ident = idx > 0
                && checker
                    .source()
                    .as_bytes()
                    .get(idx - 1)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
            let edit_text = if prev_ident
                && replacement
                    .as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                format!(" {replacement}")
            } else {
                replacement.clone()
            };
            checker.report_with_fix(
                RULE.since("1.18"),
                call.range(),
                format!("{deprecated} Write {replacement}, which is what tsearch returns."),
                Fix::safe_edit(Edit::range_replacement(edit_text, call.range())),
            );
        }
        None => checker.report(
            RULE.since("1.18"),
            call.range(),
            format!("{deprecated} {FIND_SIMPLEX}"),
        ),
    }
}

fn find_simplex_call(checker: &Checker<'_>, call: &ExprCall) -> Option<String> {
    let [tri, xi] = &*call.arguments.args else {
        return None;
    };
    let with_parentheses =
        |arg: &Expr| parenthesized_range(arg.into(), (&call.arguments).into(), checker.tokens());
    if !call.arguments.keywords.is_empty()
        || xi.is_starred_expr()
        || !matches!(
            tri,
            Expr::Name(_) | Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_)
        )
        || with_parentheses(tri).is_some()
        || has_comment(checker, call)
    {
        return None;
    }
    let object = checker.slice(tri);
    let points = checker.slice(with_parentheses(xi).unwrap_or(xi.range()));
    // The call let the first argument span lines.
    Some(if object.contains(['\n', '\r']) {
        format!("({object}).find_simplex({points})")
    } else {
        format!("{object}.find_simplex({points})")
    })
}

pub fn check_import(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::Import(import) => {
            for alias in &import.names {
                if let Some((since, message, fix)) = module_import(&alias.name)
                    && !in_compat_code(checker)
                {
                    checker.report_full(
                        RULE.since(since),
                        RULE.severity,
                        alias.name.range(),
                        message,
                        fix,
                    );
                }
            }
        }
        Stmt::ImportFrom(import) if import.level == 0 => check_import_from(checker, import),
        _ => {}
    }
}

fn module_import(module: &Identifier) -> Option<(&'static str, String, Option<Fix>)> {
    let path = path_below_scipy(module)?;
    if path.first() == Some(&"odr") {
        return Some(("1.17", ODR.to_owned(), None));
    }
    let public = PrivateModule::find(&path)?.public_path();
    let message = format!(
        "{module} is a private module that SciPy deprecated, and every name read from it warns \
         with DeprecationWarning or raises AttributeError on SciPy 1.18.1. The public names are in \
         scipy.{public}."
    );
    let edit = Edit::range_replacement(format!("scipy.{public}"), module.range());
    Some((PRIVATE_SINCE, message, Some(Fix::unsafe_edit(edit))))
}

fn path_below_scipy(module: &Identifier) -> Option<Vec<&str>> {
    let mut segments = module.as_str().split('.');
    (segments.next() == Some("scipy")).then(|| segments.collect())
}

fn check_import_from(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    let Some(module) = &import.module else {
        return;
    };
    let Some(path) = path_below_scipy(module) else {
        return;
    };
    if in_compat_code(checker) {
        return;
    }
    if path.first() == Some(&"odr") {
        checker.report(RULE.since("1.17"), module.range(), ODR);
    } else if let Some((private, is_submodule)) = enclosing_private_module(&path) {
        let public_names = if is_submodule {
            None
        } else {
            public_names(private, &import.names)
        };
        let public = private.public_path();
        let deprecated = format!("{module} is a private module that SciPy deprecated, so this");
        match public_names {
            Some(public_name) => checker.report_with_fix(
                RULE.since(PRIVATE_SINCE),
                module.range(),
                format!(
                    "{deprecated} import warns with DeprecationWarning on SciPy 1.18.1. Import \
                     from scipy.{public}, which holds the same objects."
                ),
                Fix::applicable_edit(
                    Edit::range_replacement(format!("scipy.{public}"), module.range()),
                    move_safety(public_name),
                ),
            ),
            None => checker.report(
                RULE.since(PRIVATE_SINCE),
                module.range(),
                format!(
                    "{deprecated} import warns with DeprecationWarning or raises ImportError on \
                     SciPy 1.18.1. Import from scipy.{public}."
                ),
            ),
        }
    } else {
        for alias in &import.names {
            if let Some((since, message, fix)) = imported_member(module, &path, alias) {
                checker.report_full(
                    RULE.since(since),
                    RULE.severity,
                    alias.name.range(),
                    message,
                    fix,
                );
            }
        }
    }
}

/// Find the private module at `path` or above it, and whether `path` is below that module.
fn enclosing_private_module(path: &[&str]) -> Option<(&'static PrivateModule, bool)> {
    (1..=path.len())
        .find_map(|depth| Some((PrivateModule::find(&path[..depth])?, depth < path.len())))
}

/// Returns `None` if the public module lacks one of the imported names.
fn public_names(private: &PrivateModule, names: &[Alias]) -> Option<PublicName> {
    names
        .iter()
        .map(|alias| private.public_name(alias.name.as_str()))
        .try_fold(PublicName::SameObject, |least, name| Some(least.max(name?)))
}

fn imported_member(
    module: &Identifier,
    path: &[&str],
    alias: &Alias,
) -> Option<(&'static str, String, Option<Fix>)> {
    let name = alias.name.as_str();
    let hint = match (path, name) {
        ([], "odr") => return Some(("1.17", ODR.to_owned(), None)),
        (["cluster", "vq"], "py_vq") => {
            // The import keeps the name that the rest of the file uses.
            let new = if alias.asname.is_some() {
                "vq"
            } else {
                "vq as py_vq"
            };
            let edit = Edit::range_replacement(new.to_owned(), alias.name.range());
            return Some((
                "1.18",
                format!(
                    "{module}.py_vq {WARNS_WHEN_CALLED} Import vq, which takes the same arguments."
                ),
                Some(Fix::unsafe_edit(edit)),
            ));
        }
        (["spatial"], "tsearch") => FIND_SIMPLEX,
        _ => match manual_replacement(path, name) {
            Some(hint) => hint,
            None => return imported_private_module(module, path, name),
        },
    };
    Some((
        "1.18",
        format!("{module}.{name} {WARNS_WHEN_CALLED} {hint}"),
        None,
    ))
}

fn imported_private_module(
    module: &Identifier,
    path: &[&str],
    name: &str,
) -> Option<(&'static str, String, Option<Fix>)> {
    let public = PrivateModule::find(&[path, &[name]].concat())?.public_path();
    let message = format!(
        "{module}.{name} is a private module that SciPy deprecated, and every name read from it \
         warns with DeprecationWarning or raises AttributeError on SciPy 1.18.1. The public names \
         are in scipy.{public}."
    );
    Some((PRIVATE_SINCE, message, None))
}
