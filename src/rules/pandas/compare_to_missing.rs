use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{CmpOp, Expr, ExprCompare};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, has_comment, is_column, method_call, module_member, qualified_in, range_in_parent,
    value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/compare-to-missing",
    name: "compare-to-missing",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Test for missing values with `isna()`, because no value equals a missing one.",
};

pub fn check<'a>(checker: &mut Checker<'a>, compare: &'a ExprCompare) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let ([op @ (CmpOp::Eq | CmpOp::NotEq)], [left, right]) =
        (compare.ops.as_ref(), compare.operands.as_ref())
    else {
        return;
    };
    let is_equal = *op == CmpOp::Eq;
    let left_range = range_in_parent(checker, left, compare.into());
    let Some(finding) = (if is_missing(checker, right) {
        Some(missing_value(checker, left, left_range, is_equal))
    } else if right.is_none_literal_expr() {
        none_in_mask(checker, compare, left, is_equal)
    } else {
        missing_text(checker, left, right, is_equal)
    }) else {
        return;
    };

    let (tested, message, rewrite) = finding;
    let drops_comment = has_comment(checker, TextRange::new(compare.start(), tested.start()))
        || has_comment(checker, TextRange::new(tested.end(), compare.end()));
    let fix = rewrite.filter(|_| !drops_comment).map(|rewrite| {
        Fix::unsafe_edits(
            Edit::range_replacement(rewrite.text, compare.range()),
            rewrite.import,
        )
    });
    checker.report_full(&RULE, RULE.severity, compare.range(), message, fix);
}

/// The range of the tested value, which the fix keeps, the message and the replacement.
type Finding = (TextRange, String, Option<Rewrite>);

const fn test_name(is_equal: bool) -> &'static str {
    if is_equal { "isna" } else { "notna" }
}

/// `df["b"] == np.nan`.
fn missing_value<'a>(
    checker: &Checker<'a>,
    value: &'a Expr,
    range: TextRange,
    is_equal: bool,
) -> Finding {
    let test = test_name(is_equal);
    let source = checker.slice(range);
    let outcome = if is_equal {
        "never true"
    } else {
        "always true, missing or not"
    };
    if is_numpy_value(checker, value) {
        return (
            range,
            format!(
                "A comparison with a missing value is {outcome}. Write pd.{test}({source}) \
                 instead, which works on a NumPy array."
            ),
            module_member(checker, "pandas", "pd", test).map(|(function, import)| Rewrite {
                text: format!("{function}({source})"),
                import,
            }),
        );
    }
    let is_primary = range != value.range()
        || matches!(
            value,
            Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_) | Expr::Call(_)
        );
    let text = if is_primary {
        format!("{source}.{test}()")
    } else {
        format!("({source}).{test}()")
    };
    (
        range,
        format!("A comparison with a missing value is {outcome}. Write {text} instead."),
        Some(Rewrite::from(text)),
    )
}

/// `df["k"].astype(str) == "nan"`.
fn missing_text<'a>(
    checker: &Checker<'a>,
    left: &'a Expr,
    right: &'a Expr,
    is_equal: bool,
) -> Option<Finding> {
    let Expr::StringLiteral(text) = right else {
        return None;
    };
    let (attr, arguments) = method_call(left)?;
    let ([dtype], []) = (arguments.args.as_ref(), arguments.keywords.as_ref()) else {
        return None;
    };
    if !matches!(text.value.to_str(), "nan" | "NaN" | "None" | "<NA>" | "NaT")
        || attr.attr.as_str() != "astype"
        || !checker.semantic().match_builtin_expr(dtype, "str")
    {
        return None;
    }
    let range = value_range(checker, attr);
    let text = format!("{}.{}()", checker.slice(range), test_name(is_equal));
    Some((
        range,
        format!(
            "astype(str) keeps missing values missing in pandas 3, so this text never matches \
             them. Write {text} instead."
        ),
        Some(Rewrite::from(text)),
    ))
}

/// `df["b"] == None` inside a subscript. Elsewhere the value is more often one item of a dict.
fn none_in_mask<'a>(
    checker: &Checker<'a>,
    compare: &ExprCompare,
    left: &'a Expr,
    is_equal: bool,
) -> Option<Finding> {
    let is_index = checker.semantic().current_expressions().any(|expr| {
        matches!(
            expr,
            Expr::Subscript(outer) if outer.slice.range().contains_range(compare.range())
        )
    });
    if !is_index || !is_column(left) {
        return None;
    }
    let range = range_in_parent(checker, left, compare.into());
    let text = format!("{}.{}()", checker.slice(range), test_name(is_equal));
    let outcome = if is_equal { "False" } else { "True" };
    Some((
        range,
        format!(
            "A comparison with None is {outcome} for every row, missing or not. Write {text} \
             instead."
        ),
        Some(Rewrite::from(text)),
    ))
}

/// `np.nan`, `pd.NA`, `pd.NaT`, `math.nan` or `float("nan")`.
fn is_missing<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if let Expr::Call(call) = expr {
        return checker.semantic().match_builtin_expr(&call.func, "float")
            && call.arguments.keywords.is_empty()
            && matches!(
                call.arguments.args.as_ref(),
                [Expr::StringLiteral(text)] if matches!(text.value.to_str(), "nan" | "NaN")
            );
    }
    [
        ("numpy", &["nan", "NaN", "NAN"][..]),
        ("pandas", &["NA", "NaT"]),
        ("math", &["nan"]),
    ]
    .iter()
    .any(|(module, members)| {
        qualified_in(checker, expr, module)
            .is_some_and(|name| matches!(name.segments(), [_, member] if members.contains(member)))
    })
}

/// Returns `true` for the result of a `NumPy` call, or a name that holds nothing else.
fn is_numpy_value<'a>(checker: &Checker<'a>, value: &'a Expr) -> bool {
    is_numpy_call(checker, value)
        || checker.all_assignments_match(value, |assigned| is_numpy_call(checker, assigned))
}

/// `np.arange(3)` or a method of one, such as `np.arange(3).reshape(3, 1)`.
fn is_numpy_call<'a>(checker: &Checker<'a>, value: &'a Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    checker.resolves_unambiguously_to_module(&call.func, "numpy")
        || matches!(
            call.func.as_ref(),
            Expr::Attribute(attr) if is_numpy_call(checker, &attr.value)
        )
}
