use super::numpy_attr;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/iterator-to-array",
    name: "iterator-to-array",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Materialize iterators and sets before passing them to NumPy.",
};

fn constructor(name: &str) -> bool {
    matches!(name, "array" | "asarray" | "asanyarray")
}

pub(super) fn accepts(name: &str) -> bool {
    constructor(name)
        || matches!(
            name,
            "sum"
                | "nansum"
                | "prod"
                | "nanprod"
                | "max"
                | "min"
                | "amax"
                | "amin"
                | "nanmax"
                | "nanmin"
                | "argmax"
                | "argmin"
                | "ptp"
                | "mean"
                | "nanmean"
                | "median"
                | "nanmedian"
                | "std"
                | "nanstd"
                | "var"
                | "nanvar"
                | "average"
                | "any"
                | "all"
                | "unique"
                | "sort"
                | "cumsum"
                | "concatenate"
                | "stack"
                | "vstack"
                | "hstack"
                | "column_stack"
                | "dstack"
                | "isnan"
                | "isfinite"
                | "abs"
        )
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(first) = call.arguments.find_positional(0) else {
        return;
    };
    if !matches!(
        first,
        Expr::Call(_) | Expr::Generator(_) | Expr::Set(_) | Expr::SetComp(_)
    ) || numpy_attr(checker, &call.func).is_none()
    {
        return;
    }
    let (wrapper, kind) = match first {
        Expr::Generator(g) if !g.parenthesized => ("", "generator"),
        Expr::Generator(_) => ("list", "generator"),
        Expr::Call(c) if iterator(checker, c) => ("list", "iterator"),
        _ if constructor(name) && set(checker, first) => ("sorted", "set"),
        _ => return,
    };
    let fix = if wrapper.is_empty() || checker.semantic().has_builtin_binding(wrapper) {
        let text = checker.slice(first);
        let replacement = if wrapper.is_empty() {
            format!("[{text}]")
        } else {
            format!("{wrapper}({text})")
        };
        Some(Fix::unsafe_edit(Edit::range_replacement(
            replacement,
            first.range(),
        )))
    } else {
        None
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("numpy.{name} does not unpack this {kind}. Materialize the values first."),
        fix,
    );
}

pub(super) fn check_isin(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.iter_source_order().any(ArgOrKeyword::is_variadic)
        || args.find_argument_value("element", 0).is_none()
        || (args.find_positional(1).is_some() && args.find_keyword("test_elements").is_some())
        || args
            .keywords
            .iter()
            .filter(|kw| {
                kw.arg
                    .as_ref()
                    .is_some_and(|arg| arg.as_str() == "test_elements")
            })
            .count()
            > 1
    {
        return;
    }
    let Some(value) = args.find_argument_value("test_elements", 1) else {
        return;
    };
    let unambiguous_set =
        match value {
            Expr::Call(factory) => {
                set(checker, value)
                    && (factory.func.as_name_expr().is_some_and(|name| {
                        checker.semantic().has_builtin_binding(name.id.as_str())
                    }) || checker.resolves_unambiguously_to_module(&factory.func, "builtins"))
            }
            _ => set(checker, value),
        };
    if unambiguous_set
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
        && checker
            .semantic()
            .matches_qualified_name(&call.func, &["numpy", "isin"])
    {
        checker.report(&RULE, value.range(), "numpy.isin treats this set as one object. For membership in its elements, pass a sequence instead.");
    }
}

fn iterator(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(
        checker.semantic().resolve_builtin_symbol(&call.func),
        Some("map" | "zip" | "filter" | "reversed" | "enumerate" | "iter")
    ) || call.arguments.is_empty()
        && matches!(&*call.func, Expr::Attribute(a) if matches!(a.attr.as_str(), "values" | "items"))
}

fn set(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(expr, Expr::Set(_) | Expr::SetComp(_))
        || matches!(expr, Expr::Call(c) if matches!(checker.semantic().resolve_builtin_symbol(&c.func), Some("set" | "frozenset")))
}
