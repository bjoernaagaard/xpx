use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{CmpOp, Expr, ExprIf, Int, Number, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{deletion, is_column, is_missing, method_call, range_in_parent};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/empty-guard",
    name: "empty-guard",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop the test for an empty frame around a reduction that gives NaN by itself.",
};

/// Check `df["a"].mean() if len(df) else float("nan")`.
pub fn check<'a>(checker: &mut Checker<'a>, conditional: &'a ExprIf) {
    if !checker.is_rule_enabled(&RULE)
        || !is_reduction(checker, &conditional.body)
        || !is_filled_test(checker, &conditional.test)
        || !is_missing(checker, &conditional.orelse)
    {
        return;
    }
    let message = format!(
        "{} is nan for an empty Series already, with no error and no warning. Drop the test for an \
         empty frame.",
        checker.slice(conditional.body.as_ref())
    );
    let value = range_in_parent(checker, &conditional.body, conditional.into());
    let fix = deletion(checker, TextRange::new(value.end(), conditional.end()));
    checker.report_full(&RULE, RULE.severity, conditional.range(), message, fix);
}

/// `df["a"].mean()`, `(df["a"] < 1).mean()` or `float(df["a"].mean())`.
fn is_reduction(checker: &Checker<'_>, value: &Expr) -> bool {
    if let Expr::Call(call) = value
        && let ([inner], []) = (
            call.arguments.args.as_ref(),
            call.arguments.keywords.as_ref(),
        )
        && checker.semantic().match_builtin_expr(&call.func, "float")
    {
        return is_column_reduction(inner);
    }
    is_column_reduction(value)
}

fn is_column_reduction(value: &Expr) -> bool {
    let Some((attr, _)) = method_call(value) else {
        return false;
    };
    matches!(
        attr.attr.as_str(),
        "mean" | "median" | "std" | "var" | "min" | "max" | "quantile" | "sem" | "skew" | "kurt"
    ) && any_over_expr(&attr.value, is_column)
        && !is_numpy_array(&attr.value)
}

/// `df["a"].to_numpy()` and `df["a"].values`. A reduction of an empty array warns or raises.
fn is_numpy_array(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        matches!(
            inner,
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "to_numpy" | "values")
        )
    })
}

/// `len(df)`, `len(df) > 0`, `not df.empty` or `df.size`.
fn is_filled_test(checker: &Checker<'_>, test: &Expr) -> bool {
    match test {
        Expr::Call(call) => {
            call.arguments.len() == 1
                && call.arguments.find_positional(0).is_some()
                && checker.semantic().match_builtin_expr(&call.func, "len")
        }
        Expr::Compare(compare) => matches!(
            compare.as_single(),
            Some((length @ Expr::Call(_), CmpOp::Gt, Expr::NumberLiteral(number)))
                if matches!(&number.value, Number::Int(zero) if *zero == Int::ZERO)
                    && is_filled_test(checker, length)
        ),
        Expr::UnaryOp(unary) => {
            unary.op == UnaryOp::Not
                && matches!(
                    unary.operand.as_ref(),
                    Expr::Attribute(attr) if attr.attr.as_str() == "empty"
                )
        }
        Expr::Attribute(attr) => attr.attr.as_str() == "size",
        _ => false,
    }
}
