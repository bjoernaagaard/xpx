use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprCall, ExprDictComp};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, is_name, method_without_arguments, module_member, receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/enumerate-map-encoding",
    name: "enumerate-map-encoding",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Number the values of a column with `pd.factorize` instead of a dict of codes.",
};

/// Check a call to `map` or `replace`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(method), [codes], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let is_map = method.attr.as_str() == "map";
    let is_sorted = match codes {
        Expr::DictComp(comprehension) => {
            let Some(values) = enumerated_values(checker, comprehension) else {
                return;
            };
            match builtin_argument(checker, values, "sorted") {
                Some(values) if is_map && is_unique_of(values, &method.value) => true,
                None if is_unique_of(values, &method.value) => false,
                _ => return,
            }
        }
        _ if is_map && is_zipped_range(checker, codes, &method.value) => false,
        _ => return,
    };

    let column = receiver_source(checker, call);
    let (option, order) = if is_sorted {
        (", sort=True", "in sorted order")
    } else {
        ("", "in the same order")
    };
    let message = format!(
        "This builds a dict of codes and looks every value up in it. Write \
         pd.factorize({column}{option})[0], which numbers the values {order}."
    );
    let rewrite =
        module_member(checker, "pandas", "pd", "factorize").map(|(function, import)| Rewrite {
            text: format!("{function}({column}{option})[0]"),
            import,
        });
    report_rewrite(checker, &RULE, call, message, rewrite);
}

/// `values` in `{value: code for code, value in enumerate(values)}`.
fn enumerated_values<'a>(
    checker: &Checker<'_>,
    comprehension: &'a ExprDictComp,
) -> Option<&'a Expr> {
    let [clause] = comprehension.generators.as_ref() else {
        return None;
    };
    let Expr::Tuple(target) = &clause.target else {
        return None;
    };
    let [Expr::Name(code), Expr::Name(value)] = target.elts.as_slice() else {
        return None;
    };
    let is_code_by_value = comprehension
        .key
        .as_deref()
        .is_some_and(|key| is_name(key, value.id.as_str()))
        && is_name(&comprehension.value, code.id.as_str());
    if !is_code_by_value || clause.is_async || !clause.ifs.is_empty() {
        return None;
    }
    builtin_argument(checker, &clause.iter, "enumerate")
}

/// `argument` in `name(argument)`, where `name` is a builtin.
fn builtin_argument<'a>(checker: &Checker<'_>, expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let ([argument], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    checker
        .semantic()
        .match_builtin_expr(&call.func, name)
        .then_some(argument)
}

/// `dict(zip(column.unique(), range(n)))`, also with `strict=` for `zip`.
fn is_zipped_range(checker: &Checker<'_>, codes: &Expr, column: &Expr) -> bool {
    let Some(Expr::Call(zip)) = builtin_argument(checker, codes, "dict") else {
        return false;
    };
    let [values, range] = zip.arguments.args.as_ref() else {
        return false;
    };
    checker.semantic().match_builtin_expr(&zip.func, "zip")
        && zip
            .arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.as_deref() == Some("strict"))
        && is_unique_of(values, column)
        && builtin_argument(checker, range, "range").is_some()
}

/// Returns `true` for `column.unique()`.
fn is_unique_of(values: &Expr, column: &Expr) -> bool {
    matches!(
        method_without_arguments(values),
        Some((source, "unique")) if ComparableExpr::from(source) == ComparableExpr::from(column)
    )
}
