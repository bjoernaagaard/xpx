use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::{Token, TokenKind, parenthesized_range};
use ruff_python_ast::visitor::{Visitor, walk_keyword};
use ruff_python_ast::{
    Alias, ArgOrKeyword, Expr, ExprAttribute, ExprCall, ExprContext, Keyword, Number, Operator,
    Stmt, StmtImportFrom, helpers::any_over_expr,
};
use ruff_text_size::{Ranged, TextRange, TextSize};

use super::{argument_range, grouped_operand, has_comment, numpy_attr, numpy_fix, resolves_to};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::upgrade::Variant;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/removed-in-numpy-2",
    name: "removed-in-numpy-2",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace APIs removed in NumPy 2.x.",
};

const MOVED_LIB_NAMES: &[&str] = &[
    "angle",
    "append",
    "apply_along_axis",
    "apply_over_axes",
    "array_split",
    "asarray_chkfinite",
    "average",
    "bartlett",
    "bincount",
    "blackman",
    "broadcast_arrays",
    "broadcast_shapes",
    "broadcast_to",
    "c_",
    "column_stack",
    "common_type",
    "copy",
    "corrcoef",
    "cov",
    "delete",
    "diag",
    "diag_indices",
    "diag_indices_from",
    "diagflat",
    "diff",
    "digitize",
    "dsplit",
    "dstack",
    "ediff1d",
    "emath",
    "expand_dims",
    "extract",
    "eye",
    "fill_diagonal",
    "fix",
    "flip",
    "fliplr",
    "flipud",
    "fromregex",
    "genfromtxt",
    "get_include",
    "gradient",
    "hamming",
    "hanning",
    "histogram",
    "histogram2d",
    "histogram_bin_edges",
    "histogramdd",
    "hsplit",
    "i0",
    "imag",
    "index_exp",
    "info",
    "insert",
    "interp",
    "intersect1d",
    "iscomplex",
    "iscomplexobj",
    "isin",
    "isneginf",
    "isposinf",
    "isreal",
    "isrealobj",
    "issubdtype",
    "iterable",
    "ix_",
    "kaiser",
    "kron",
    "load",
    "loadtxt",
    "mask_indices",
    "median",
    "meshgrid",
    "mgrid",
    "mintypecode",
    "nan_to_num",
    "nanargmax",
    "nanargmin",
    "nancumprod",
    "nancumsum",
    "nanmax",
    "nanmean",
    "nanmedian",
    "nanmin",
    "nanpercentile",
    "nanprod",
    "nanquantile",
    "nanstd",
    "nansum",
    "nanvar",
    "ndenumerate",
    "ndindex",
    "ogrid",
    "packbits",
    "pad",
    "percentile",
    "piecewise",
    "place",
    "poly",
    "poly1d",
    "polyadd",
    "polyder",
    "polydiv",
    "polyfit",
    "polyint",
    "polymul",
    "polysub",
    "polyval",
    "put_along_axis",
    "quantile",
    "r_",
    "ravel_multi_index",
    "real",
    "real_if_close",
    "roots",
    "rot90",
    "s_",
    "save",
    "savetxt",
    "savez",
    "savez_compressed",
    "select",
    "setdiff1d",
    "setxor1d",
    "show_runtime",
    "sinc",
    "sort_complex",
    "split",
    "take_along_axis",
    "tile",
    "tri",
    "tril",
    "tril_indices",
    "tril_indices_from",
    "trim_zeros",
    "triu",
    "triu_indices",
    "triu_indices_from",
    "typename",
    "union1d",
    "unique",
    "unpackbits",
    "unravel_index",
    "unwrap",
    "vander",
    "vectorize",
    "vsplit",
];

fn is_moved_lib_name(name: &str) -> bool {
    MOVED_LIB_NAMES.binary_search(&name).is_ok()
}

// The curated 1.25 bound marks availability of numpy.exceptions.
// Top-level exception names were removed in 2.0, independently of that floor.
fn is_moved_exception(name: &str) -> bool {
    matches!(
        name,
        "AxisError"
            | "ComplexWarning"
            | "VisibleDeprecationWarning"
            | "TooHardError"
            | "ModuleDeprecationWarning"
            | "DTypePromotionError"
    )
}

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    match stmt {
        Stmt::Import(imp) => {
            for alias in &imp.names {
                if let Some((variant, hint)) = removed_module(alias.name.as_str()) {
                    checker.report(
                        variant,
                        alias.name.range(),
                        format!("NumPy 2 has no module {}. {hint}", alias.name),
                    );
                }
            }
        }
        Stmt::ImportFrom(imp) if imp.level == 0 => check_import_from(checker, imp),
        _ => {}
    }
}

fn check_import_from(checker: &mut Checker<'_>, imp: &StmtImportFrom) {
    let Some(module) = &imp.module else { return };
    let path = module.as_str();
    match path {
        "numpy" => check_numpy_from_import(checker, imp, module),
        "numpy.lib" => check_numpy_lib_from_import(checker, imp, module),
        "numpy.testing" => {
            for alias in &imp.names {
                if matches!(
                    alias.name.as_str(),
                    "dec" | "decorators" | "nosetester" | "Tester" | "raises" | "run_module_suite"
                ) {
                    checker.report(
                        module_variant("testing", Some(&alias.name)),
                        alias.name.range(),
                        format!("numpy.testing no longer has {}. Use pytest.", alias.name),
                    );
                }
            }
        }
        _ => {
            let Some((variant, hint)) = removed_module(path) else {
                return;
            };
            if let Some(dest) = fixable_from_import_module(path) {
                checker.report_with_fix(
                    variant,
                    module.range(),
                    format!("NumPy 2 has no module {path}. Import from {dest}."),
                    Fix::unsafe_edit(Edit::range_replacement(dest.to_owned(), module.range())),
                );
            } else {
                checker.report(
                    variant,
                    module.range(),
                    format!("NumPy 2 has no module {path}. {hint}"),
                );
            }
        }
    }
}

fn check_numpy_from_import(
    checker: &mut Checker<'_>,
    imp: &StmtImportFrom,
    module: &ruff_python_ast::Identifier,
) {
    let single_line = !checker.slice(imp).contains('\n');
    let has_star = imp.names.iter().any(|a| a.name.as_str() == "*");
    if single_line
        && !has_star
        && !imp.names.is_empty()
        && imp
            .names
            .iter()
            .all(|a| is_moved_exception(a.name.as_str()))
    {
        checker.report_with_fix(
            RULE.since("2.0"),
            imp.range(),
            "NumPy 2 no longer has these names in numpy. Import them from numpy.exceptions.",
            Fix::unsafe_edit(Edit::range_replacement(
                "numpy.exceptions".into(),
                module.range(),
            )),
        );
        return;
    }
    if single_line
        && !has_star
        && imp.names.len() == 1
        && let Some(dest) = match imp.names[0].name.as_str() {
            "RankWarning" => Some("numpy.exceptions"),
            "byte_bounds" => Some("numpy.lib.array_utils"),
            _ => None,
        }
    {
        checker.report_with_fix(
            RULE.since("2.0"),
            imp.range(),
            format!(
                "NumPy 2 no longer has numpy.{}. Import it from {dest}.",
                imp.names[0].name
            ),
            Fix::unsafe_edit(Edit::range_replacement(dest.to_owned(), module.range())),
        );
        return;
    }
    for alias in &imp.names {
        let name = alias.name.as_str();
        if is_moved_exception(name) {
            let fix = import_move_fix(checker, imp, module, alias, "numpy.exceptions");
            checker.report_full(
                RULE.since("2.0"),
                RULE.severity,
                alias.name.range(),
                format!("NumPy 2 no longer has numpy.{name}. Import it from numpy.exceptions."),
                fix,
            );
        } else if let Some(hint) = match name {
            "RankWarning" => Some("Import it from numpy.exceptions."),
            "trapz" => Some("Import trapezoid instead."),
            "byte_bounds" => Some("Import it from numpy.lib.array_utils."),
            _ => None,
        } {
            checker.report(
                RULE.since("2.0"),
                alias.name.range(),
                format!("NumPy 2 no longer has numpy.{name}. {hint}"),
            );
        } else if is_removed_numpy_import(name) {
            let hint = removed_name_hint(name);
            checker.report(
                RULE.bounded(name_since(name), None),
                alias.name.range(),
                format!("NumPy 2 no longer has numpy.{name}. {hint}"),
            );
        }
    }
}

fn check_numpy_lib_from_import(
    checker: &mut Checker<'_>,
    imp: &StmtImportFrom,
    module: &ruff_python_ast::Identifier,
) {
    if !imp.names.iter().any(|a| is_moved_lib_name(a.name.as_str())) {
        return;
    }
    let keeps_lib = imp
        .names
        .iter()
        .any(|a| a.name.as_str() == "*" || !is_moved_lib_name(a.name.as_str()));
    if !keeps_lib {
        checker.report_with_fix(
            RULE.since("2.0"),
            imp.range(),
            "NumPy 2 removed these names from numpy.lib. Import them from numpy, where they are the same functions.",
            Fix::safe_edit(Edit::range_replacement("numpy".into(), module.range())),
        );
        return;
    }
    for alias in &imp.names {
        if is_moved_lib_name(alias.name.as_str()) {
            let fix = import_move_fix(checker, imp, module, alias, "numpy");
            checker.report_full(
                RULE.since("2.0"),
                RULE.severity,
                alias.name.range(),
                format!(
                    "NumPy 2 removed {} from numpy.lib. Import it from numpy, where it is the same function.",
                    alias.name
                ),
                fix,
            );
        }
    }
}

fn import_move_fix(
    checker: &Checker<'_>,
    imp: &StmtImportFrom,
    module: &ruff_python_ast::Identifier,
    alias: &Alias,
    target_module: &str,
) -> Option<Fix> {
    if imp.names.len() == 1 {
        return Some(Fix::unsafe_edit(Edit::range_replacement(
            target_module.to_owned(),
            module.range(),
        )));
    }
    if has_comment(checker, alias) || imp.names.iter().any(|a| a.name.as_str() == "*") {
        return None;
    }
    let delete_edit = remove_import_alias(checker, imp, alias)?;
    let source = checker.source();
    let imp_end = usize::from(imp.end());
    let rest = &source[imp_end..];
    let rel_nl = rest.find('\n').unwrap_or(rest.len());
    let trailing = rest[..rel_nl].trim_end_matches('\r');
    let code_before_comment = trailing.split('#').next().unwrap_or(trailing);
    if !code_before_comment.trim().is_empty() {
        return None;
    }
    let line_end = TextSize::try_from(imp_end + trailing.len()).ok()?;
    let imp_start = usize::from(imp.start());
    let line_start = source[..imp_start].rfind('\n').map_or(0, |i| i + 1);
    let prefix = &source[line_start..imp_start];
    if !prefix.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return None;
    }
    let nl = checker.stylist().line_ending().as_str();
    let insert_edit = Edit::insertion(
        format!(
            "{nl}{prefix}from {target_module} import {}",
            checker.slice(alias)
        ),
        line_end,
    );
    Some(Fix::unsafe_edits(delete_edit, [insert_edit]))
}

fn remove_import_alias(checker: &Checker<'_>, imp: &StmtImportFrom, alias: &Alias) -> Option<Edit> {
    let tokens = checker.tokens();
    let before = tokens.in_range(TextRange::new(imp.start(), alias.start()));
    if let Some(comma) = adjacent_comma(before.iter().rev().copied()) {
        return Some(Edit::range_deletion(TextRange::new(
            comma.start(),
            alias.end(),
        )));
    }
    let after = tokens.in_range(TextRange::new(alias.end(), imp.end()));
    if let Some(comma) = adjacent_comma(after.iter().copied()) {
        let mut end = comma.end();
        let tail = &checker.source()[usize::from(end)..usize::from(imp.end())];
        let horiz_ws = tail.len() - tail.trim_start_matches([' ', '\t']).len();
        end += TextSize::try_from(horiz_ws).ok()?;
        return Some(Edit::range_deletion(TextRange::new(alias.start(), end)));
    }
    None
}

fn adjacent_comma(tokens: impl Iterator<Item = Token>) -> Option<Token> {
    for token in tokens {
        match token.kind() {
            TokenKind::NonLogicalNewline | TokenKind::Newline => {}
            TokenKind::Comma => return Some(token),
            _ => return None,
        }
    }
    None
}

fn fixable_from_import_module(path: &str) -> Option<&'static str> {
    match path {
        "numpy.linalg.linalg" => Some("numpy.linalg"),
        "numpy.fft.helper" => Some("numpy.fft"),
        "numpy.testing.utils" => Some("numpy.testing"),
        _ => path.strip_prefix("numpy.lib.").and_then(|sub| {
            matches!(
                sub,
                "function_base"
                    | "type_check"
                    | "shape_base"
                    | "index_tricks"
                    | "arraysetops"
                    | "nanfunctions"
                    | "polynomial"
                    | "twodim_base"
                    | "ufunclike"
                    | "histograms"
                    | "arraypad"
            )
            .then_some("numpy")
        }),
    }
}

fn removed_module(path: &str) -> Option<(Variant, &'static str)> {
    let mut parts = path.strip_prefix("numpy.")?.split('.');
    let (since, hint) = module_info(parts.next()?, parts.next())?;
    Some((RULE.since(since), hint))
}

fn module_variant(first: &str, second: Option<&str>) -> Variant {
    let since = match (first, second) {
        ("testing", Some("dec" | "raises" | "Tester" | "run_module_suite")) => Some("1.25"),
        _ => module_info(first, second).map(|(since, _)| since),
    };
    RULE.bounded(since, None)
}

fn module_info(first: &str, second: Option<&str>) -> Option<(&'static str, &'static str)> {
    Some(match (first, second) {
        ("distutils", _) => (
            "1.23",
            "Build the extension with meson-python or setuptools.",
        ),
        ("dual", _) => ("1.23", "Import the functions from numpy or scipy."),
        ("compat", _) => ("2.0", "Delete the import, because it only served Python 2."),
        ("math", _) | ("lib", Some("math")) => ("1.25", "Import the standard math module."),
        ("oldnumeric" | "numarray", _) => ("1.9", "Port the code to numpy."),
        ("core", Some("umath_tests")) => {
            ("1.15", "Use np.matmul or np.einsum for what it computed.")
        }
        ("linalg", Some("linalg")) => ("2.0", "Import from numpy.linalg."),
        ("fft", Some("helper")) => ("2.0", "Import from numpy.fft."),
        ("testing", Some("decorators" | "nosetester")) => ("1.15", "Use pytest."),
        ("testing", Some("utils")) => ("1.15", "Import from numpy.testing."),
        ("lib", Some("financial")) => (
            "1.18",
            "Install numpy-financial and import numpy_financial.",
        ),
        ("lib", Some("arrayterator")) => ("2.0", "Import Arrayterator from numpy.lib."),
        (
            "lib",
            Some(
                "utils" | "function_base" | "type_check" | "shape_base" | "index_tricks"
                | "arraysetops" | "nanfunctions" | "polynomial" | "twodim_base" | "ufunclike"
                | "histograms" | "arraypad",
            ),
        ) => ("2.0", "Import its public names from numpy."),
        _ => return None,
    })
}

pub(super) fn attribute(checker: &mut Checker<'_>, attr: &ExprAttribute, parent: Option<&Expr>) {
    if attr.ctx != ExprContext::Load || in_assignment_target(checker, attr) {
        return;
    }
    if let Some(submod) = numpy_attr(checker, &attr.value) {
        check_two_level_attribute(checker, attr, submod);
        return;
    }
    if !resolves_to(checker, &attr.value, "numpy")
        || !checker
            .semantic()
            .matches_qualified_name(&attr.value, &["numpy"])
    {
        return;
    }
    check_top_level_attribute(checker, attr, parent);
}

fn in_assignment_target(checker: &Checker<'_>, attr: &ExprAttribute) -> bool {
    let range = attr.range();
    match checker.semantic().current_statement() {
        Stmt::Assign(a) => a.targets.iter().any(|t| t.range().contains_range(range)),
        Stmt::AugAssign(a) => a.target.range().contains_range(range),
        Stmt::AnnAssign(a) => a.target.range().contains_range(range),
        _ => false,
    }
}

fn check_two_level_attribute(
    checker: &mut Checker<'_>,
    attr: &ExprAttribute,
    submod: &ExprAttribute,
) {
    let np = checker.slice(&*submod.value);
    let sub = submod.attr.as_str();
    let name = attr.attr.as_str();
    match (sub, name) {
        ("lib", "RankWarning") => {
            let fix = (!has_comment(checker, attr)).then(|| {
                Fix::safe_edit(Edit::range_replacement(format!("{np}.exceptions.RankWarning"), attr.range()),
                )
            });
            checker.report_full(
                RULE.since("2.0").replacement(&[2, 0]),
                RULE.severity,
                attr.range(),
                format!(
                    "{np}.lib.RankWarning was removed in NumPy 2. Write {np}.exceptions.RankWarning, which is the same class."
                ),
                fix,
            );
        }
        ("lib", n) if is_moved_lib_name(n) => {
            let del_range =
                TextRange::new(expr_end_with_parens(checker, &submod.value, submod), submod.end());
            let fix = (!has_comment(checker, del_range))
                .then(|| Fix::safe_edit(Edit::range_deletion(del_range)));
            checker.report_full(
                RULE.since("2.0"),
                RULE.severity,
                attr.range(),
                format!(
                    "NumPy 2 removed the np.lib copy of {n}. Write {np}.{n}, which is the same function."
                ),
                fix,
            );
        }
        (
            "lib",
            "function_base"
            | "type_check"
            | "shape_base"
            | "index_tricks"
            | "arraysetops"
            | "nanfunctions"
            | "twodim_base"
            | "ufunclike"
            | "histograms"
            | "arraypad",
        ) => {
            let submod_parenthesized =
                parenthesized_range(submod.into(), attr.into(), checker.tokens()).is_some();
            let del_range =
                TextRange::new(expr_end_with_parens(checker, &submod.value, submod), attr.end());
            let fix = (!submod_parenthesized && !has_comment(checker, del_range))
                .then(|| Fix::unsafe_edit(Edit::range_deletion(del_range)));
            checker.report_full(
                module_variant(sub, Some(name)),
                RULE.severity,
                attr.range(),
                format!("NumPy 2 has no {np}.lib.{name}. Write {np}."),
                fix,
            );
        }
        ("linalg", "linalg") | ("fft", "helper") | ("testing", "utils") => {
            let del_range =
                TextRange::new(expr_end_with_parens(checker, &attr.value, attr), attr.end());
            let fix = (!has_comment(checker, del_range))
                .then(|| Fix::unsafe_edit(Edit::range_deletion(del_range)));
            checker.report_full(
                module_variant(sub, Some(name)),
                RULE.severity,
                attr.range(),
                format!("NumPy 2 has no {np}.{sub}.{name}. Write {np}.{sub}."),
                fix,
            );
        }
        ("lib", "math") => checker.report(
            module_variant(sub, Some(name)),
            attr.range(),
            format!("NumPy 2 has no {np}.lib.math. Import the standard math module."),
        ),
        ("lib", "financial") => checker.report(
            module_variant(sub, Some(name)),
            attr.range(),
            format!(
                "NumPy 2 has no {np}.lib.financial. Install numpy-financial and import numpy_financial."
            ),
        ),
        ("lib", "arrayterator") => checker.report(
            module_variant(sub, Some(name)),
            attr.range(),
            format!("NumPy 2 has no {np}.lib.arrayterator. Use {np}.lib.Arrayterator."),
        ),
        ("lib", "utils") => checker.report(
            module_variant(sub, Some(name)),
            attr.range(),
            format!("NumPy 2 has no {np}.lib.utils. Use the same names on {np}."),
        ),
        ("core", "umath_tests") => checker.report(
            module_variant(sub, Some(name)),
            attr.range(),
            format!(
                "NumPy 2 has no {np}.core.umath_tests. Use np.matmul or np.einsum for what it computed."
            ),
        ),
        ("testing", "raises") => checker.report(
            module_variant(sub, Some(name)),
            attr.range(),
            format!("NumPy 2 has no {np}.testing.raises. Use pytest.raises."),
        ),
        ("testing", "dec" | "decorators" | "nosetester" | "Tester" | "run_module_suite") => {
            checker.report(
                module_variant(sub, Some(name)),
                attr.range(),
                format!("NumPy 2 has no {np}.testing.{name}. Use pytest."),
            );
        }
        _ => {}
    }
}

fn check_top_level_attribute(
    checker: &mut Checker<'_>,
    attr: &ExprAttribute,
    parent: Option<&Expr>,
) {
    let np = checker.slice(&*attr.value);
    let name = attr.attr.as_str();
    if let Some(builtin) = builtin_alias_target(name) {
        let in_match_case_header = matches!(
            checker.semantic().current_statement(),
            Stmt::Match(m) if !m.subject.range().contains_range(attr.range())
        );
        let fix = (!in_match_case_header
            && checker.semantic().has_builtin_binding(builtin)
            && !has_comment(checker, attr))
        .then(|| {
            let repl = with_leading_space_if_needed(checker, attr.start(), builtin);
            Fix::safe_edit(Edit::range_replacement(repl, attr.range()))
        });
        checker.report_full(
            RULE.bounded(name_since(name), None),
            RULE.severity,
            attr.range(),
            format!(
                "{np}.{name} was an alias of the builtin {builtin} and is gone since NumPy 1.24. Write {builtin}."
            ),
            fix,
        );
        return;
    }
    if let Some((new, kind_msg)) = safe_attr_rename(name) {
        checker.report_with_fix(
            RULE.bounded(name_since(name), None),
            attr.range(),
            format!("{np}.{name} was removed in NumPy 2. Write {np}.{new}{kind_msg}"),
            Fix::safe_edit(Edit::range_replacement(new.to_owned(), attr.attr.range())),
        );
        return;
    }
    if let Some((new, kind_msg)) = versioned_attr_rename(name) {
        let fix = Fix::safe_edit(Edit::range_replacement(new.to_owned(), attr.attr.range()));
        checker.report_with_fix(
            RULE.since("2.0").replacement(&[2, 0]),
            attr.range(),
            format!("{np}.{name} was removed in NumPy 2. Write {np}.{new}{kind_msg}"),
            fix,
        );
        return;
    }
    match name {
        "PZERO" => {
            let fix = (!has_comment(checker, attr))
                .then(|| Fix::safe_edit(Edit::range_replacement("0.0".into(), attr.range())));
            checker.report_full(
                RULE.since("2.0"),
                RULE.severity,
                attr.range(),
                format!("{np}.PZERO was removed in NumPy 2. Write 0.0."),
                fix,
            );
        }
        "NINF" | "NZERO" => check_negative_constant(checker, attr, parent, np, name),
        // `numpy.exceptions` was added in NumPy 1.25; `numpy.exceptions.RankWarning` in NumPy 2.0.
        "AxisError"
        | "ComplexWarning"
        | "VisibleDeprecationWarning"
        | "TooHardError"
        | "ModuleDeprecationWarning"
        | "DTypePromotionError"
        | "RankWarning" => {
            let min_numpy: &[u64] = if name == "RankWarning" {
                &[2, 0]
            } else {
                &[1, 25]
            };
            let fix = Fix::safe_edit(Edit::range_replacement(
                format!("exceptions.{name}"), attr.attr.range(),
            ));
            checker.report_with_fix(
                RULE.since("2.0").replacement(min_numpy),
                attr.range(),
                format!(
                    "{np}.{name} was removed in NumPy 2. Write {np}.exceptions.{name}, which is the same class."
                ),
                fix,
            );
        }
        "distutils" => checker.report(
            module_variant(name, None),
            attr.range(),
            format!(
                "NumPy 2 has no {np}.distutils. Build the extension with meson-python or setuptools."
            ),
        ),
        "dual" => checker.report(
            module_variant(name, None),
            attr.range(),
            format!("NumPy 2 has no {np}.dual. Use the functions of numpy or scipy."),
        ),
        "oldnumeric" | "numarray" => checker.report(
            module_variant(name, None),
            attr.range(),
            format!("NumPy 2 has no {np}.{name}. Port the code to numpy."),
        ),
        _ if is_removed_numpy_attr_only(name) => {
            let hint = removed_name_hint(name);
            checker.report(
                RULE.bounded(name_since(name), None),
                attr.range(),
                format!("NumPy 2 no longer has numpy.{name}. {hint}"),
            );
        }
        _ => {}
    }
}

fn check_negative_constant(
    checker: &mut Checker<'_>,
    attr: &ExprAttribute,
    parent: Option<&Expr>,
    np: &str,
    name: &str,
) {
    let tight = is_tight_operand(checker, attr, parent);
    let in_match_case_header = matches!(
        checker.semantic().current_statement(),
        Stmt::Match(m) if !m.subject.range().contains_range(attr.range())
    );
    let (replacement, fix) = match (name, tight) {
        ("NINF", false) => {
            let text = format!("-{np}.inf");
            let edit = (!in_match_case_header && !has_comment(checker, attr))
                .then(|| Fix::safe_edit(Edit::range_replacement(text.clone(), attr.range())));
            (text, edit)
        }
        ("NINF", true) => {
            let text = format!("(-{np}.inf)");
            let edit = (!in_match_case_header && !has_comment(checker, attr))
                .then(|| Fix::unsafe_edit(Edit::range_replacement(text.clone(), attr.range())));
            (text, edit)
        }
        (_, false) => {
            let text = "-0.0".to_owned();
            let edit = (!has_comment(checker, attr))
                .then(|| Fix::safe_edit(Edit::range_replacement(text.clone(), attr.range())));
            (text, edit)
        }
        (_, true) => {
            let text = "(-0.0)".to_owned();
            let edit = (!has_comment(checker, attr))
                .then(|| Fix::unsafe_edit(Edit::range_replacement(text.clone(), attr.range())));
            (text, edit)
        }
    };
    checker.report_full(
        RULE.since("2.0"),
        RULE.severity,
        attr.range(),
        format!("{np}.{name} was removed in NumPy 2. Write {replacement}."),
        fix,
    );
}

fn is_tight_operand(checker: &Checker<'_>, attr: &ExprAttribute, parent: Option<&Expr>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    if parenthesized_range(attr.into(), parent.into(), checker.tokens()).is_some() {
        return false;
    }
    let range = attr.range();
    match parent {
        Expr::Attribute(p) => p.value.range() == range,
        Expr::Subscript(p) => p.value.range() == range,
        Expr::Call(p) => p.func.range() == range,
        Expr::BinOp(p) => p.op == Operator::Pow && p.left.range() == range,
        _ => false,
    }
}

// Imports and qualified accesses share a reporting boundary. Unverified names
// (including arbitrary ERR_* matches) stay in the unversioned count.
fn name_since(name: &str) -> Option<&'static str> {
    Some(match name {
        "asscalar" | "set_numeric_ops" => "1.16",
        "rank" => "1.18",
        "alen" => "1.19",
        _ if builtin_alias_target(name).is_some() => "1.20",
        "typeDict" => "1.21",
        "loads" | "mafromtxt" | "ndfromtxt" | "MachAr" => "1.22",
        "bool8"
        | "msort"
        | "object0"
        | "str0"
        | "bytes0"
        | "void0"
        | "int0"
        | "uint0"
        | "os"
        | "sys"
        | "warnings"
        | "fastCopyAndTranspose" => "1.24",
        "product" | "cumproduct" | "sometrue" | "alltrue" | "round_" | "find_common_type"
        | "Tester" | "math" => "1.25",
        "PZERO"
        | "NINF"
        | "NZERO"
        | "in1d"
        | "FLOATING_POINT_SUPPORT"
        | "UFUNC_BUFSIZE_DEFAULT"
        | "UFUNC_PYVALS_NAME"
        | "MAY_SHARE_BOUNDS"
        | "MAY_SHARE_EXACT"
        | "ERR_IGNORE"
        | "ERR_WARN"
        | "ERR_RAISE"
        | "ERR_CALL"
        | "ERR_PRINT"
        | "ERR_LOG"
        | "ERR_DEFAULT"
        | "FPE_DIVIDEBYZERO"
        | "FPE_OVERFLOW"
        | "FPE_UNDERFLOW"
        | "FPE_INVALID"
        | "SHIFT_DIVIDEBYZERO"
        | "SHIFT_OVERFLOW"
        | "SHIFT_UNDERFLOW"
        | "SHIFT_INVALID" => "2.0",
        _ if removed_in_two(name) || safe_attr_rename(name).is_some() => "2.0",
        _ => return None,
    })
}

fn builtin_alias_target(name: &str) -> Option<&'static str> {
    match name {
        "int" => Some("int"),
        "float" => Some("float"),
        "complex" => Some("complex"),
        "object" => Some("object"),
        "str" | "unicode" => Some("str"),
        _ => None,
    }
}

fn safe_attr_rename(name: &str) -> Option<(&'static str, &'static str)> {
    let scalar = ", which is the same type.";
    let constant = ".";
    let func = ", which takes the same arguments.";
    match name {
        "float_" => Some(("float64", scalar)),
        "complex_" | "cfloat" => Some(("complex128", scalar)),
        "unicode_" | "str0" => Some(("str_", scalar)),
        "string_" | "bytes0" => Some(("bytes_", scalar)),
        "longfloat" => Some(("longdouble", scalar)),
        "singlecomplex" => Some(("complex64", scalar)),
        "longcomplex" | "clongfloat" => Some(("clongdouble", scalar)),
        "bool8" => Some(("bool_", scalar)),
        "int0" => Some(("intp", scalar)),
        "uint0" => Some(("uintp", scalar)),
        "object0" => Some(("object_", scalar)),
        "void0" => Some(("void", scalar)),
        "typeDict" => Some(("sctypeDict", scalar)),
        "NaN" | "NAN" => Some(("nan", constant)),
        "Inf" | "Infinity" | "infty" | "PINF" => Some(("inf", constant)),
        "product" => Some(("prod", func)),
        "cumproduct" => Some(("cumprod", func)),
        "sometrue" => Some(("any", func)),
        "alltrue" => Some(("all", func)),
        "round_" => Some(("round", func)),
        "row_stack" => Some(("vstack", func)),
        "mat" => Some(("asmatrix", func)),
        "compare_chararrays" => Some(("char.compare_chararrays", func)),
        "format_parser" => Some(("rec.format_parser", func)),
        "add_newdoc" => Some(("lib.add_newdoc", func)),
        "add_docstring" => Some(("lib.add_docstring", func)),
        "tracemalloc_domain" => Some(("lib.tracemalloc_domain", func)),
        "DataSource" => Some(("lib.npyio.DataSource", func)),
        _ => None,
    }
}

/// Replacements added in `NumPy` 2.0 that raise `AttributeError` on `NumPy` 1.x.
fn versioned_attr_rename(name: &str) -> Option<(&'static str, &'static str)> {
    let func = ", which takes the same arguments.";
    match name {
        "trapz" => Some(("trapezoid", func)),
        "byte_bounds" => Some(("lib.array_utils.byte_bounds", func)),
        _ => None,
    }
}

fn removed_in_two(name: &str) -> bool {
    matches!(
        name,
        "asfarray"
            | "cast"
            | "source"
            | "who"
            | "lookfor"
            | "obj2sctype"
            | "sctype2char"
            | "issubclass_"
            | "issubsctype"
            | "issctype"
            | "maximum_sctype"
            | "sctypes"
            | "set_string_function"
            | "safe_eval"
            | "deprecate"
            | "deprecate_with_doc"
            | "disp"
            | "recfromcsv"
            | "recfromtxt"
            | "compat"
            | "nbytes"
            | "geterrobj"
            | "seterrobj"
            | "get_array_wrap"
            | "add_newdoc_ufunc"
            | "chararray"
            | "CLIP"
            | "WRAP"
            | "RAISE"
            | "MAXDIMS"
            | "BUFSIZE"
            | "ALLOW_THREADS"
    )
}

fn is_removed_numpy_common(name: &str) -> bool {
    removed_in_two(name)
        || matches!(
            name,
            "find_common_type"
                | "rank"
                | "fastCopyAndTranspose"
                | "set_numeric_ops"
                | "alen"
                | "loads"
                | "mafromtxt"
                | "ndfromtxt"
                | "math"
                | "MachAr"
                | "Tester"
                | "Uint64"
                | "Datetime64"
                | "Str0"
                | "Bytes0"
        )
}

fn is_removed_numpy_attr_only(name: &str) -> bool {
    is_removed_numpy_common(name)
        || matches!(
            name,
            "warnings"
                | "os"
                | "sys"
                | "FLOATING_POINT_SUPPORT"
                | "UFUNC_BUFSIZE_DEFAULT"
                | "UFUNC_PYVALS_NAME"
                | "MAY_SHARE_BOUNDS"
                | "MAY_SHARE_EXACT"
        )
        || ["ERR_", "FPE_", "SHIFT_"].iter().any(|prefix| {
            name.strip_prefix(prefix).is_some_and(|rest| {
                !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_uppercase())
            })
        })
}

fn is_removed_numpy_import(name: &str) -> bool {
    is_removed_numpy_common(name)
        || builtin_alias_target(name).is_some()
        || matches!(
            name,
            "PZERO" | "NINF" | "NZERO" | "msort" | "asscalar" | "in1d"
        )
        || safe_attr_rename(name).is_some()
}

fn removed_name_hint(name: &str) -> &'static str {
    if let Some(hint) = removed_alias_hint(name) {
        return hint;
    }
    match name {
        "asfarray" => "Use np.asarray with a float dtype.",
        "find_common_type" => "Use np.result_type or np.promote_types.",
        "cast" => "Use np.asarray(x, dtype=dtype).",
        "source" => "Use inspect.getsource.",
        "who" => "Use locals() or a debugger.",
        "lookfor" => "Search the NumPy documentation instead.",
        "obj2sctype" => "Use np.dtype(obj).type.",
        "sctype2char" => "Use np.dtype(obj).char.",
        "issubclass_" => "Use the builtin issubclass.",
        "issubsctype" => "Use np.issubdtype.",
        "issctype" => "Use issubclass(rep, np.generic).",
        "maximum_sctype" | "sctypes" => "Name the dtypes you need.",
        "set_string_function" => "Use np.set_printoptions with a formatter.",
        "rank" => "Use np.ndim.",
        "safe_eval" => "Use ast.literal_eval.",
        "deprecate" | "deprecate_with_doc" => {
            "Call warnings.warn with a DeprecationWarning, or use warnings.deprecated."
        }
        "disp" => "Use print.",
        "fastCopyAndTranspose" => "Use a.T.copy().",
        "recfromcsv" => "Use np.genfromtxt with delimiter=\",\", names=True and dtype=None.",
        "recfromtxt" | "ndfromtxt" => "Use np.genfromtxt.",
        "mafromtxt" => "Use np.genfromtxt with usemask=True.",
        "compat" => "Delete it, because it only served Python 2.",
        "nbytes" => "Use np.dtype(t).itemsize.",
        "geterrobj" | "seterrobj" => "Use np.errstate, np.geterr or np.seterr.",
        "set_numeric_ops" => "Define __array_ufunc__ on the subclass instead.",
        "add_newdoc_ufunc" => "Set the __doc__ of the ufunc instead.",
        "chararray" => {
            "Use an array with a str or bytes dtype, because np.char.chararray is deprecated too."
        }
        "alen" => "Use len.",
        "loads" => "Use pickle.loads.",
        "math" => "Import the standard math module.",
        "warnings" => "Import the standard warnings module.",
        "os" => "Import the standard os module.",
        "sys" => "Import the standard sys module.",
        "MachAr" => "Use np.finfo.",
        "CLIP" => "Pass the string \"clip\".",
        "WRAP" => "Pass the string \"wrap\".",
        "RAISE" => "Pass the string \"raise\".",
        "Tester" => "Run the tests with pytest.",
        "Uint64" => "Use np.uint64.",
        "Datetime64" => "Use np.datetime64.",
        _ => "It was an internal constant with no replacement.",
    }
}

fn removed_alias_hint(name: &str) -> Option<&'static str> {
    Some(match name {
        "int" => "Use the builtin int.",
        "float" => "Use the builtin float.",
        "complex" => "Use the builtin complex.",
        "object" => "Use the builtin object.",
        "str" | "unicode" => "Use the builtin str.",
        "float_" => "Use np.float64.",
        "complex_" | "cfloat" => "Use np.complex128.",
        "unicode_" | "str0" | "Str0" => "Use np.str_.",
        "string_" | "bytes0" | "Bytes0" => "Use np.bytes_.",
        "longfloat" => "Use np.longdouble.",
        "singlecomplex" => "Use np.complex64.",
        "longcomplex" | "clongfloat" => "Use np.clongdouble.",
        "bool8" => "Use np.bool_.",
        "int0" => "Use np.intp.",
        "uint0" => "Use np.uintp.",
        "object0" => "Use np.object_.",
        "void0" => "Use np.void.",
        "typeDict" => "Use np.sctypeDict.",
        "NaN" | "NAN" => "Use np.nan.",
        "Inf" | "Infinity" | "infty" | "PINF" => "Use np.inf.",
        "NINF" => "Use -np.inf.",
        "PZERO" => "Use 0.0.",
        "NZERO" => "Use -0.0.",
        "product" => "Use np.prod.",
        "cumproduct" => "Use np.cumprod.",
        "sometrue" => "Use np.any.",
        "alltrue" => "Use np.all.",
        "round_" => "Use np.round.",
        "row_stack" => "Use np.vstack.",
        "mat" => "Use np.asmatrix.",
        "compare_chararrays" => "Use np.char.compare_chararrays.",
        "format_parser" => "Use np.rec.format_parser.",
        "add_newdoc" => "Use np.lib.add_newdoc.",
        "add_docstring" => "Use np.lib.add_docstring.",
        "tracemalloc_domain" => "Use np.lib.tracemalloc_domain.",
        "DataSource" => "Use np.lib.npyio.DataSource.",
        "msort" => "Use np.sort(a, axis=0).",
        "asscalar" => "Use the item method of the array.",
        "in1d" => "Use np.isin.",
        _ => return None,
    })
}

pub(super) fn call(checker: &mut Checker<'_>, call: &ExprCall) {
    check_dtype_a_code(checker, call);
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    let name = attr.attr.as_str();
    match name {
        "ptp" => {
            check_ptp_method(checker, call, attr);
            return;
        }
        "tostring" => {
            check_tostring_method(checker, call, attr);
            return;
        }
        "itemset" => {
            check_itemset_method(checker, call, attr);
            return;
        }
        "corrcoef" if numpy_attr(checker, &attr.value).is_some_and(|m| m.attr.as_str() == "ma") => {
            check_removed_keywords(checker, call, &["fix_imports", "bias", "ddof"]);
            return;
        }
        _ => {}
    }
    if numpy_attr(checker, &call.func).is_none() {
        return;
    }
    check_numpy_call(checker, call, attr, name);
}

fn check_numpy_call(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute, name: &str) {
    match name {
        "msort" => check_msort(checker, call, attr),
        "asscalar" => check_asscalar(checker, call),
        "in1d" => {
            let np = checker.slice(&*attr.value);
            checker.report_with_fix(
                RULE.since("2.0"),
                call.range(),
                format!(
                    "{np}.in1d was removed in NumPy 2.4. Write {np}.isin(...), and add .ravel() when the first argument has more than one dimension."
                ),
                Fix::unsafe_edit(Edit::range_replacement("isin".into(), attr.attr.range())),
            );
        }
        "reshape" => check_reshape_newshape(checker, call, attr),
        "quantile" | "nanquantile" | "percentile" | "nanpercentile" => {
            check_interpolation_kw(checker, call);
        }
        "save" | "corrcoef" => {
            check_removed_keywords(checker, call, &["fix_imports", "bias", "ddof"]);
        }
        "array2string" => check_removed_keywords(checker, call, &["style"]),
        "histogram" | "histogram2d" | "histogramdd" => check_normed_kw(checker, call),
        "bincount" => check_bincount_minlength(checker, call),
        "array" => check_array_copy_false(checker, call, attr),
        "fromstring" => check_fromstring(checker, call, attr),
        _ => {}
    }
}

fn check_msort(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let args = &call.arguments;
    if args.args.len() != 1 || !args.keywords.is_empty() || args.args[0].is_starred_expr() {
        return;
    }
    let arg = &args.args[0];
    let arg_range = argument_range(checker, arg, args);
    let np = checker.slice(&*attr.value);
    let unparenthesized_gen = arg.is_generator_expr() && arg_range == arg.range();
    let fix = (!has_comment(checker, call) && !unparenthesized_gen).then(|| {
        Fix::safe_edits(
            Edit::range_replacement("sort".into(), attr.attr.range()),
            [Edit::insertion(", axis=0".into(), arg_range.end())],
        )
    });
    checker.report_full(
        RULE.bounded(name_since("msort"), None),
        RULE.severity,
        call.range(),
        format!(
            "{np}.msort was removed in NumPy 2. Write {np}.sort({}, axis=0).",
            checker.slice(arg_range)
        ),
        fix,
    );
}

fn check_asscalar(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.args.len() != 1 || !args.keywords.is_empty() || args.args[0].is_starred_expr() {
        return;
    }
    let arg = &args.args[0];
    let arg_range = argument_range(checker, arg, args);
    let arg_text = checker.slice(arg_range);
    let simple = matches!(
        arg,
        Expr::Name(_) | Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_)
    );
    let multiline = arg_text.contains('\n');
    let (replacement, fix) = if simple {
        let text = if multiline && arg_range == arg.range() {
            format!("({arg_text}).item()")
        } else {
            format!("{arg_text}.item()")
        };
        let edit = (!has_comment(checker, call)).then(|| {
            let repl = with_leading_space_if_needed(checker, call.start(), &text);
            Fix::safe_edit(Edit::range_replacement(repl, call.range()))
        });
        (text, edit)
    } else {
        let text = if arg_range == arg.range() {
            format!("({arg_text}).item()")
        } else {
            format!("{arg_text}.item()")
        };
        let edit = (!has_comment(checker, call)).then(|| {
            let repl = with_leading_space_if_needed(checker, call.start(), &text);
            Fix::unsafe_edit(Edit::range_replacement(repl, call.range()))
        });
        (text, edit)
    };
    checker.report_full(
        RULE.bounded(name_since("asscalar"), None),
        RULE.severity,
        call.range(),
        format!("asscalar was removed. Write {replacement}."),
        fix,
    );
}

fn is_module_ptp(checker: &Checker<'_>, value: &Expr) -> bool {
    if resolves_to(checker, value, "numpy") {
        return true;
    }
    match value {
        Expr::Name(n) => matches!(
            n.id.as_str(),
            "np" | "numpy" | "ma" | "jnp" | "cp" | "cupy" | "xp" | "torch" | "da"
        ),
        Expr::Attribute(a) => {
            a.attr.as_str() == "ma"
                && matches!(&*a.value, Expr::Name(n) if matches!(n.id.as_str(), "np" | "numpy"))
        }
        _ => false,
    }
}

fn check_ptp_method(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    if is_module_ptp(checker, &attr.value) {
        return;
    }
    let receiver = checker.slice(&*attr.value);
    let fix = if matches!(
        &*attr.value,
        Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_)
    ) {
        None
    } else if call.arguments.is_empty() {
        numpy_fix(checker, call.range(), None, "", &format!("ptp({receiver})"))
    } else {
        let inner = checker
            .slice(TextRange::new(
                call.arguments.start() + TextSize::new(1),
                call.arguments.end() - TextSize::new(1),
            ))
            .trim();
        let needs_gen_parens = call.arguments.args.len() == 1
            && call.arguments.keywords.is_empty()
            && matches!(&call.arguments.args[0], Expr::Generator(g) if !g.parenthesized);
        let formatted_args = if needs_gen_parens {
            format!("({inner})")
        } else {
            inner.to_owned()
        };
        numpy_fix(
            checker,
            call.range(),
            None,
            "",
            &format!("ptp({receiver}, {formatted_args})"),
        )
    };
    let msg = if call.arguments.is_empty() {
        format!("ndarray.ptp was removed in NumPy 2. Write np.ptp({receiver}).")
    } else {
        format!("ndarray.ptp was removed in NumPy 2. Write np.ptp({receiver}, ...).")
    };
    checker.report_full(RULE.since("2.0"), RULE.severity, call.range(), msg, fix);
}

fn check_tostring_method(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let args = &call.arguments;
    let valid = args.is_empty()
        || (args.args.is_empty()
            && args.keywords.len() == 1
            && args.keywords[0].arg.as_deref() == Some("order"));
    if !valid {
        return;
    }
    let receiver = checker.slice(&*attr.value);
    let msg = if let Some(kw) = args.keywords.first() {
        format!(
            "tostring was removed in NumPy 2.3. Write {receiver}.tobytes(order={}), which returns the same bytes.",
            checker.slice(&kw.value)
        )
    } else {
        format!(
            "tostring was removed in NumPy 2.3. Write {receiver}.tobytes(), which returns the same bytes."
        )
    };
    checker.report_with_fix(
        RULE.since("1.19"),
        call.range(),
        msg,
        Fix::unsafe_edit(Edit::range_replacement("tobytes".into(), attr.attr.range())),
    );
}

fn check_itemset_method(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let is_stmt = checker.semantic().current_expression_parent().is_none()
        && matches!(
            checker.semantic().current_statement(),
            Stmt::Expr(e) if e.value.range() == call.range()
        );
    let args = &call.arguments;
    let plain = args.keywords.is_empty() && !args.args.iter().any(Expr::is_starred_expr);
    let recv_range = parenthesized_range((&*attr.value).into(), attr.into(), checker.tokens())
        .unwrap_or_else(|| attr.value.range());
    let recv = grouped_operand(checker, &attr.value, recv_range);

    let replacement = if is_stmt && plain && !has_comment(checker, call) {
        match args.args.as_ref() {
            [Expr::Tuple(t), v] if t.parenthesized && !t.is_empty() => {
                let raw = checker.slice(t);
                let inner = &raw[1..raw.len() - 1];
                Some(format!(
                    "{recv}[{inner}] = {}",
                    checker.slice(argument_range(checker, v, args))
                ))
            }
            [i, v]
                if matches!(i, Expr::NumberLiteral(n) if matches!(n.value, Number::Int(_)))
                    || matches!(i, Expr::BinOp(_) | Expr::UnaryOp(_)) =>
            {
                Some(format!(
                    "{recv}.flat[{}] = {}",
                    checker.slice(argument_range(checker, i, args)),
                    checker.slice(argument_range(checker, v, args))
                ))
            }
            [i, j, v] => Some(format!(
                "{recv}[{}, {}] = {}",
                checker.slice(argument_range(checker, i, args)),
                checker.slice(argument_range(checker, j, args)),
                checker.slice(argument_range(checker, v, args))
            )),
            [i, j, k, v] => Some(format!(
                "{recv}[{}, {}, {}] = {}",
                checker.slice(argument_range(checker, i, args)),
                checker.slice(argument_range(checker, j, args)),
                checker.slice(argument_range(checker, k, args)),
                checker.slice(argument_range(checker, v, args))
            )),
            _ => None,
        }
    } else {
        None
    };

    let replace_range = parenthesized_range(
        call.into(),
        checker.semantic().current_statement().into(),
        checker.tokens(),
    )
    .unwrap_or_else(|| call.range());
    let (msg, fix) = match replacement {
        Some(text) => (
            format!("ndarray.itemset was removed in NumPy 2. Write {text}."),
            Some(Fix::unsafe_edit(Edit::range_replacement(
                text,
                replace_range,
            ))),
        ),
        None => (
            format!(
                "ndarray.itemset was removed in NumPy 2. Write {recv}[index] = value, or {recv}.flat[i] = value for a flat position."
            ),
            None,
        ),
    };
    checker.report_full(RULE.since("2.0"), RULE.severity, call.range(), msg, fix);
}

fn expr_end_with_parens(checker: &Checker<'_>, child: &Expr, parent: &ExprAttribute) -> TextSize {
    parenthesized_range(child.into(), parent.into(), checker.tokens())
        .unwrap_or_else(|| child.range())
        .end()
}

fn with_leading_space_if_needed(checker: &Checker<'_>, start: TextSize, text: &str) -> String {
    let idx = usize::from(start);
    let prev_ident = idx > 0
        && checker
            .source()
            .as_bytes()
            .get(idx - 1)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let next_ident = text
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    if prev_ident && next_ident {
        format!(" {text}")
    } else {
        text.to_owned()
    }
}

fn check_reshape_newshape(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let args = &call.arguments;
    let Some(newshape) = args.find_keyword("newshape") else {
        return;
    };
    let single_plain_first = args.args.len() == 1
        && !args.args[0].is_starred_expr()
        && matches!(args.iter_source_order().next(), Some(ArgOrKeyword::Arg(_)));
    let is_safe_form = single_plain_first
        && (args.keywords.len() == 1
            || (args.keywords.len() == 2
                && args.keywords[0].arg.as_deref() == Some("newshape")
                && args.keywords[1].arg.as_deref() == Some("order")));

    let np = checker.slice(&*attr.value);
    if is_safe_form {
        let val_range = argument_range(checker, &newshape.value, args);
        let del_range = TextRange::new(newshape.start(), val_range.start());
        let fix = (!has_comment(checker, del_range))
            .then(|| Fix::safe_edit(Edit::range_deletion(del_range)));
        checker.report_full(
            RULE.since("2.1"),
            RULE.severity,
            call.range(),
            format!(
                "reshape(newshape=) was removed in NumPy 2.4. Pass the shape by position to {np}.reshape."
            ),
            fix,
        );
        return;
    }

    if single_plain_first {
        let kept: Vec<&str> = args
            .keywords
            .iter()
            .filter(|kw| kw.arg.as_deref() != Some("newshape"))
            .map(|kw| checker.slice(kw))
            .collect();
        let fix = (!kept.is_empty() && !has_comment(checker, args)).then(|| {
            let a_text = checker.slice(argument_range(checker, &args.args[0], args));
            let s_text = checker.slice(argument_range(checker, &newshape.value, args));
            Fix::unsafe_edit(Edit::range_replacement(
                format!("({a_text}, {s_text}, {})", kept.join(", ")),
                args.range(),
            ))
        });
        checker.report_full(
            RULE.since("2.1"),
            RULE.severity,
            call.range(),
            format!(
                "reshape(newshape=) was removed in NumPy 2.4. Pass the shape by position to {np}.reshape."
            ),
            fix,
        );
        return;
    }

    checker.report(
        RULE.since("2.1"),
        call.range(),
        "reshape(newshape=) was removed in NumPy 2.4. Pass the shape by position after the array.",
    );
}

fn check_interpolation_kw(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let Some(kw) = args.find_keyword("interpolation") else {
        return;
    };
    if args.find_keyword("method").is_some() {
        return;
    }
    let Some(arg_id) = &kw.arg else { return };
    // `method=` was added in NumPy 1.22 (positional index 5 on quantile/percentile) and rejects
    // `None` (unlike `interpolation=None`), so only promote string literals with no unpacking or
    // positional collision.
    let edit = Edit::range_replacement("method".into(), arg_id.range());
    let safe_call = matches!(kw.value, Expr::StringLiteral(_))
        && !args.keywords.iter().any(|k| k.arg.is_none())
        && !args.args.iter().any(Expr::is_starred_expr)
        && args.args.len() <= 5;
    let fix = if safe_call {
        Fix::safe_edit(edit)
    } else {
        Fix::unsafe_edit(edit)
    };
    checker.report_with_fix(
        RULE.since("1.22").replacement(&[1, 22]),
        kw.range(),
        format!(
            "interpolation= was removed from {} in NumPy 2.4. Write method={}, which takes the same values.",
            checker.slice(&*call.func),
            checker.slice(&kw.value)
        ),
        fix,
    );
}

fn check_removed_keywords(checker: &mut Checker<'_>, call: &ExprCall, names: &[&str]) {
    let args = &call.arguments;
    let matching: Vec<&Keyword> = args
        .keywords
        .iter()
        .filter(|kw| kw.arg.as_deref().is_some_and(|n| names.contains(&n)))
        .collect();
    if matching.is_empty() {
        return;
    }
    let fix = if matching.len() == 1 {
        remove_keyword_argument(args, matching[0], checker.tokens(), checker.source())
            .map(Fix::unsafe_edit)
    } else if !has_comment(checker, args) {
        let kept: Vec<&str> = args
            .iter_source_order()
            .filter_map(|item| match item {
                ArgOrKeyword::Arg(e) => Some(checker.slice(argument_range(checker, e, args))),
                ArgOrKeyword::Keyword(kw) => kw
                    .arg
                    .as_deref()
                    .is_none_or(|n| !names.contains(&n))
                    .then(|| checker.slice(kw)),
            })
            .collect();
        Some(Fix::unsafe_edit(Edit::range_replacement(
            format!("({})", kept.join(", ")),
            args.range(),
        )))
    } else {
        None
    };
    let func_name = checker.slice(&*call.func);
    let first_kw = matching[0].arg.as_deref().unwrap_or("");
    let msg = if first_kw == "style" {
        "array2string no longer takes the style keyword, which NumPy 1.14 stopped using. Delete it."
            .to_owned()
    } else {
        format!(
            "{func_name} no longer takes the {first_kw} keyword, which had no effect. Delete it."
        )
    };
    checker.report_full(
        RULE.since(match first_kw {
            "style" => "1.14",
            "fix_imports" => "2.1",
            _ => "1.10", // corrcoef bias and ddof
        }),
        RULE.severity,
        call.range(),
        msg,
        fix,
    );
}

fn check_normed_kw(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let Some(kw) = args.find_keyword("normed") else {
        return;
    };
    let fix = args
        .find_keyword("density")
        .is_none()
        .then(|| {
            kw.arg
                .as_ref()
                .map(|id| Fix::unsafe_edit(Edit::range_replacement("density".into(), id.range())))
        })
        .flatten();
    checker.report_full(
        RULE.since("1.15"),
        RULE.severity,
        kw.range(),
        format!(
            "normed= was removed from {} in NumPy 1.24. Write density={}.",
            checker.slice(&*call.func),
            checker.slice(&kw.value)
        ),
        fix,
    );
}

fn check_bincount_minlength(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(kw) = call.arguments.find_keyword("minlength") else {
        return;
    };
    if !kw.value.is_none_literal_expr() {
        return;
    }
    checker.report_with_fix(
        RULE.since("1.19"),
        kw.range(),
        "bincount raises on minlength=None since NumPy 2.3. Write minlength=0, which meant the same.",
        Fix::safe_edit(Edit::range_replacement("0".into(), kw.value.range())),
    );
}

fn in_copy_test(checker: &Checker<'_>) -> bool {
    for stmt in checker.semantic().current_statements() {
        match stmt {
            Stmt::With(w)
                if w.items.iter().any(|item| {
                    any_over_expr(&item.context_expr, |e| match e {
                        Expr::Call(c) => match &*c.func {
                            Expr::Name(n) => n.id.as_str() == "raises",
                            Expr::Attribute(a) => a.attr.as_str() == "raises",
                            _ => false,
                        },
                        _ => false,
                    })
                }) =>
            {
                return true;
            }
            Stmt::FunctionDef(f) if function_has_copy_true(&f.body) => return true,
            _ => {}
        }
    }
    false
}

fn function_has_copy_true(body: &[Stmt]) -> bool {
    struct CopyTrueVisitor {
        found: bool,
    }
    impl<'a> Visitor<'a> for CopyTrueVisitor {
        fn visit_keyword(&mut self, keyword: &'a Keyword) {
            if keyword.arg.as_deref() == Some("copy")
                && matches!(&keyword.value, Expr::BooleanLiteral(b) if b.value)
            {
                self.found = true;
                return;
            }
            if !self.found {
                walk_keyword(self, keyword);
            }
        }
    }
    let mut visitor = CopyTrueVisitor { found: false };
    visitor.visit_body(body);
    visitor.found
}

fn check_array_copy_false(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let args = &call.arguments;
    let Some(copy_kw) = args.find_keyword("copy") else {
        return;
    };
    if !matches!(&copy_kw.value, Expr::BooleanLiteral(b) if !b.value) || in_copy_test(checker) {
        return;
    }
    let np = checker.slice(&*attr.value);
    let single_pos = args.args.len() == 1 && !args.args[0].is_starred_expr();
    let to_asarray = single_pos
        && (args.keywords.len() == 1
            || (args.keywords.len() == 2
                && args.keywords[0].arg.as_deref() == Some("dtype")
                && args.keywords[1].arg.as_deref() == Some("copy")));

    if to_asarray {
        let fix =
            remove_keyword_argument(args, copy_kw, checker.tokens(), checker.source()).map(|del| {
                Fix::unsafe_edits(
                    Edit::range_replacement("asarray".into(), attr.attr.range()),
                    [del],
                )
            });
        checker.report_full(
            RULE.since("2.0"),
            RULE.severity,
            call.range(),
            format!(
                "np.array(copy=False) raises on NumPy 2 when it must copy. Write {np}.asarray(...), which copies only when needed."
            ),
            fix,
        );
        return;
    }

    checker.report_with_fix(
        RULE.since("2.0"),
        call.range(),
        "np.array(copy=False) raises on NumPy 2 when it must copy. Write copy=None, which copies only when needed, as np.asarray does.",
        Fix::unsafe_edit(Edit::range_replacement("None".into(), copy_kw.value.range())),
    );
}

fn check_dtype_a_code(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(kw) = call.arguments.find_keyword("dtype") {
        check_dtype_a_expr(checker, &kw.value);
        if let Expr::List(list) = &kw.value {
            check_dtype_a_list(checker, list);
        }
    }
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    if attr.attr.as_str() == "astype" {
        if let Some(first) = call.arguments.find_positional(0) {
            check_dtype_a_expr(checker, first);
        }
    } else if attr.attr.as_str() == "dtype" && numpy_attr(checker, &call.func).is_some() {
        if let Some(first) = call.arguments.find_positional(0) {
            check_dtype_a_expr(checker, first);
        }
        for arg in &call.arguments.args {
            if let Expr::List(list) = arg {
                check_dtype_a_list(checker, list);
            }
        }
    }
}

fn check_dtype_a_list(checker: &mut Checker<'_>, list: &ruff_python_ast::ExprList) {
    for elt in &list.elts {
        if let Expr::Tuple(tuple) = elt
            && let Some(second) = tuple.elts.get(1)
        {
            check_dtype_a_expr(checker, second);
        }
    }
}

fn check_dtype_a_expr(checker: &mut Checker<'_>, expr: &Expr) {
    match expr {
        Expr::StringLiteral(s) if !s.value.is_implicit_concatenated() => {}
        Expr::BytesLiteral(b) if !b.value.is_implicit_concatenated() => {}
        _ => return,
    }
    let raw = checker.slice(expr);
    let Some(a_offset) = dtype_a_byte_offset(raw) else {
        return;
    };
    let mut fixed = raw.to_owned();
    fixed.replace_range(a_offset..=a_offset, "S");
    let a_pos = expr.start() + TextSize::try_from(a_offset).expect("offset fits within literal");
    checker.report_with_fix(
        RULE.since("2.0"),
        expr.range(),
        format!(
            "The dtype code \"a\" was removed in NumPy 2.5. Write {fixed}, which is the same dtype."
        ),
        Fix::unsafe_edit(Edit::range_replacement(
            "S".into(),
            TextRange::at(a_pos, TextSize::new(1)),
        )),
    );
}

fn dtype_a_byte_offset(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut idx = 0;
    if bytes
        .first()
        .is_some_and(|b| matches!(b, b'b' | b'B' | b'r' | b'R' | b'u' | b'U'))
    {
        idx = 1;
    }
    let quote = *bytes.get(idx)?;
    if !matches!(quote, b'"' | b'\'') || bytes.len() < idx + 3 || *bytes.last()? != quote {
        return None;
    }
    let inner_start = idx + 1;
    let inner_end = bytes.len() - 1;
    let mut pos = inner_start;
    if bytes
        .get(pos)
        .is_some_and(|b| matches!(b, b'<' | b'>' | b'|' | b'='))
    {
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'a') {
        return None;
    }
    if !bytes[pos + 1..inner_end].iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(pos)
}

fn is_empty_string_literal(expr: &Expr) -> bool {
    match expr {
        Expr::StringLiteral(s) => !s.value.is_implicit_concatenated() && s.value.is_empty(),
        Expr::FString(f) => {
            !f.value.is_implicit_concatenated() && f.value.elements().next().is_none()
        }
        _ => false,
    }
}

fn check_fromstring(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let args = &call.arguments;
    if args.iter_source_order().any(ArgOrKeyword::is_variadic) {
        return;
    }
    let sep_kw = args.find_keyword("sep");
    if let Some(kw) = sep_kw
        && !is_empty_string_literal(&kw.value)
    {
        return;
    }
    let pos4 = args.args.get(3);
    if let Some(p4) = pos4
        && !is_empty_string_literal(p4)
    {
        return;
    }

    let rename_edit = Edit::range_replacement("frombuffer".into(), attr.attr.range());
    let fix = match (sep_kw, pos4) {
        (None, None) => Some(Fix::unsafe_edit(rename_edit)),
        (Some(kw), None) => remove_keyword_argument(args, kw, checker.tokens(), checker.source())
            .map(|del| Fix::unsafe_edits(rename_edit, [del])),
        (_, Some(p4)) => (!has_comment(checker, args)).then(|| {
            let p4_range = p4.range();
            let kept: Vec<&str> = args
                .iter_source_order()
                .filter_map(|item| match item {
                    ArgOrKeyword::Arg(e) => (e.range() != p4_range)
                        .then(|| checker.slice(argument_range(checker, e, args))),
                    ArgOrKeyword::Keyword(kw) => {
                        (kw.arg.as_deref() != Some("sep")).then(|| checker.slice(kw))
                    }
                })
                .collect();
            Fix::unsafe_edits(
                rename_edit,
                [Edit::range_replacement(
                    format!("({})", kept.join(", ")),
                    args.range(),
                )],
            )
        }),
    };
    let np = checker.slice(&*attr.value);
    checker.report_full(
        RULE.since("1.14"),
        RULE.severity,
        call.range(),
        format!(
            "The binary mode of fromstring was removed in NumPy 2.3. Write {np}.frombuffer(...), and add .copy() when the code writes to the array."
        ),
        fix,
    );
}
