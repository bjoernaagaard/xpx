use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_expr, any_over_stmt};
use ruff_python_ast::{CmpOp, Expr, ExprCall, ExprCompare, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_pandas_function, qualified_in, range_in_parent, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/object-dtype-check",
    name: "object-dtype-check",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Look for text columns with `str`, because pandas 3 no longer stores text as `object`.",
};

const SELECT_BOTH: &str = "Text columns have dtype str in pandas 3. select_dtypes still matches \
                           them with object, but it warns that this will stop. Write [\"object\", \
                           \"str\"] to keep selecting both, or \"str\" for text columns only.";
const SELECT_BESIDE: &str = "Text columns have dtype str in pandas 3. select_dtypes still matches \
                             them with object, but it warns that this will stop. Write \"str\" \
                             beside object to keep selecting both, or \"str\" for text columns \
                             only.";

/// Check `df["k"].dtype == object`, `df["k"].dtype in ("object", "category")` and similar.
pub fn check_compare<'a>(checker: &mut Checker<'a>, compare: &'a ExprCompare) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((left, op, right)) = compare.as_single() else {
        return;
    };
    let Some((tested, attribute)) = dtype_of(left) else {
        return;
    };
    let index_call = |expr: &Expr| matches!(expr, Expr::Call(call) if is_pandas_function(checker, &call.func, "Index"));
    if matches!((op, attribute), (CmpOp::Eq, Tested::Dtype))
        && checker.semantic().match_builtin_expr(right, "object")
        && matches!(checker.semantic().current_statement(), Stmt::If(stmt) if stmt.test.range() == compare.range())
        && (index_call(tested) || checker.all_assignments_match(tested, index_call))
    {
        return;
    }
    let tested = checker.slice(tested);
    let message = match (op, attribute) {
        (CmpOp::Eq | CmpOp::NotEq, Tested::Dtypes) if is_object_dtype(checker, right) => {
            "Text columns have dtype str in pandas 3, so comparing dtypes with object leaves them \
             out. Select text columns with select_dtypes(include=\"str\")."
                .to_string()
        }
        (CmpOp::Eq | CmpOp::NotEq, Tested::Dtype | Tested::Name) => {
            let is_name = matches!(attribute, Tested::Name);
            let is_object = if is_name {
                is_text(right, "object")
            } else {
                is_object_dtype(checker, right)
            };
            if !is_object || is_guarded(checker) {
                return;
            }
            let test = if is_name {
                "test against"
            } else {
                "comparison with"
            };
            let (outcome, not) = if *op == CmpOp::Eq {
                ("False", "")
            } else {
                ("True", "not ")
            };
            format!(
                "Text columns have dtype str in pandas 3, so this {test} object is {outcome} for \
                 them. Write {not}pd.api.types.is_string_dtype({tested})."
            )
        }
        (CmpOp::In, Tested::Dtype | Tested::Name) | (CmpOp::NotIn, Tested::Dtype)
            if mentions_object(right) =>
        {
            "Text columns have dtype str in pandas 3, so this test against object leaves them out. \
             Call pd.api.types.is_string_dtype."
                .to_string()
        }
        _ => return,
    };
    checker.report(&RULE, compare.range(), message);
}

/// Check `df.select_dtypes("object")` and `is_object_dtype(df["k"])`.
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if matches!(call.func.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "select_dtypes")
    {
        check_first_selection(checker, call);
        for keyword in &call.arguments.keywords {
            if matches!(keyword.arg.as_deref(), Some("include" | "exclude")) {
                check_named_selection(checker, &keyword.value);
            }
        }
        return;
    }
    let ([tested], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let is_check = qualified_in(checker, &call.func, "pandas")
        .is_some_and(|name| name.segments().last() == Some(&"is_object_dtype"));
    if is_check && !is_guarded(checker) {
        let message = format!(
            "Text columns have dtype str in pandas 3, so is_object_dtype is False for them. Write \
             pd.api.types.is_string_dtype({}).",
            checker.slice(tested)
        );
        checker.report(&RULE, call.range(), message);
    }
}

/// What a comparison reads from a column or a frame.
#[derive(Clone, Copy)]
enum Tested {
    Dtype,
    Dtypes,
    Name,
}

/// `x` in `x.dtype`, `x.dtypes` and `x.dtype.name`.
fn dtype_of(expr: &Expr) -> Option<(&Expr, Tested)> {
    let attr = expr.as_attribute_expr()?;
    match attr.attr.as_str() {
        "dtype" => Some((&attr.value, Tested::Dtype)),
        "dtypes" => Some((&attr.value, Tested::Dtypes)),
        "name" => match dtype_of(&attr.value)? {
            (tested, Tested::Dtype) => Some((tested, Tested::Name)),
            _ => None,
        },
        _ => None,
    }
}

/// `df.select_dtypes("object")` and `df.select_dtypes(["object", "category"])`.
fn check_first_selection<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(first) = call.arguments.args.first() else {
        return;
    };
    let (message, fix) = if is_object(checker, first) {
        (SELECT_BOTH, both(checker, first))
    } else if any_over_expr(first, is_str) {
        return;
    } else if let Some(object) = elements(first).iter().find(|item| is_object(checker, item)) {
        (SELECT_BESIDE, Some(str_beside(checker, object, first)))
    } else if mentions_object(first) {
        (SELECT_BOTH, None)
    } else {
        return;
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// `include="object"` and `exclude=["object", "category"]`.
fn check_named_selection<'a>(checker: &mut Checker<'a>, value: &'a Expr) {
    if is_object(checker, value) {
        let fix = both(checker, value);
        checker.report_full(&RULE, RULE.severity, value.range(), SELECT_BOTH, fix);
        return;
    }
    let items = elements(value);
    if items.iter().any(is_str) {
        return;
    }
    for item in items {
        if is_object(checker, item) {
            let message = format!(
                "Text columns have dtype str in pandas 3. select_dtypes still matches them with \
                 object, but it warns that this will stop. Write {}, \"str\" to keep selecting \
                 both, or \"str\" for text columns only.",
                checker.slice(item)
            );
            let fix = str_beside(checker, item, value);
            checker.report_full(&RULE, RULE.severity, item.range(), message, Some(fix));
        }
    }
}

fn elements(expr: &Expr) -> &[Expr] {
    match expr {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => &[],
    }
}

fn both(checker: &Checker<'_>, object: &Expr) -> Option<Fix> {
    replacement(checker, object.range(), "[\"object\", \"str\"]".to_string())
}

fn str_beside(checker: &Checker<'_>, object: &Expr, list: &Expr) -> Fix {
    let end = range_in_parent(checker, object, list.into()).end();
    Fix::unsafe_edit(Edit::insertion(", \"str\"".to_string(), end))
}

fn is_text(expr: &Expr, text: &str) -> bool {
    matches!(expr, Expr::StringLiteral(literal) if literal.value.to_str() == text)
}

fn is_str(expr: &Expr) -> bool {
    is_text(expr, "str") || is_text(expr, "string")
}

/// `object`, `"object"`, `"O"` or `np.object_`.
fn is_object<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_text(expr, "object")
        || is_text(expr, "O")
        || checker.semantic().match_builtin_expr(expr, "object")
        || qualified_in(checker, expr, "numpy")
            .is_some_and(|name| matches!(name.segments(), ["numpy", "object_"]))
}

/// Like [`is_object`], and also `np.dtype("O")`.
fn is_object_dtype<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if let Expr::Call(call) = expr {
        return matches!(call.arguments.args.as_ref(), [code] if is_text(code, "O"))
            && call.arguments.keywords.is_empty()
            && qualified_in(checker, &call.func, "numpy")
                .is_some_and(|name| matches!(name.segments(), ["numpy", "dtype"]));
    }
    is_object(checker, expr)
}

/// Returns `true` if the word `object` or the text `"O"` is anywhere in `expr`.
fn mentions_object(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| match inner {
        Expr::Name(name) => name.id.as_str() == "object",
        Expr::Attribute(attr) => attr.attr.as_str() == "object",
        Expr::StringLiteral(text) => {
            let text = text.value.to_str();
            text == "O"
                || text
                    .split(|character: char| !(character.is_alphanumeric() || character == '_'))
                    .any(|word| word == "object")
        }
        _ => false,
    })
}

/// Returns `true` inside an `if` statement that also looks for the `str` dtype, with
/// `is_string_dtype` or `"str" in ...`.
fn is_guarded(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .take_while(|statement| !statement.is_function_def_stmt())
        .filter(|statement| statement.is_if_stmt())
        .any(|statement| {
            any_over_stmt(statement, |expr| match expr {
                Expr::Name(name) => name.id.as_str() == "is_string_dtype",
                Expr::Attribute(attr) => attr.attr.as_str() == "is_string_dtype",
                Expr::Compare(compare) => compare
                    .as_single()
                    .is_some_and(|(left, op, _)| *op == CmpOp::In && is_text(left, "str")),
                _ => false,
            })
        })
}
