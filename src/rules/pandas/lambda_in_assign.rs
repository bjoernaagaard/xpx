use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, ExprLambda, ExprSubscript, Operator, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    binds_or_suspends, has_comment, is_name, is_value_comparison, mentions_name, module_member,
    range_in_parent, single_index, single_parameter, substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/lambda-in-assign",
    name: "lambda-in-assign",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Name columns with `pd.col` (pandas 3.0 and later) instead of a lambda.",
};

/// Check `df.assign(b=lambda d: d["a"] * 2)`.
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    for keyword in &call.arguments.keywords {
        if keyword.arg.is_some() {
            check_value(checker, &keyword.value);
        }
    }
}

/// Check `df[lambda d: d["a"] > 2]` and `df.loc[lambda d: d["a"] > 2, "b"]`.
pub fn check_subscript<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    match subscript.slice.as_ref() {
        Expr::Tuple(indexes) if !indexes.parenthesized => {
            for index in indexes {
                check_value(checker, index);
            }
        }
        index => check_value(checker, index),
    }
}

fn check_value<'a>(checker: &mut Checker<'a>, value: &'a Expr) {
    let Expr::Lambda(lambda) = value else {
        return;
    };
    let Some(frame) = single_parameter(lambda) else {
        return;
    };
    if !mentions_name(&lambda.body, frame) || !is_expression_of_columns(&lambda.body, frame) {
        return;
    }
    let col = module_member(checker, "pandas", "pd", "col");
    let function = col.as_ref().map_or("pd.col", |(function, _)| function);
    let text = on_columns(checker, lambda, frame, function);
    let message = format!(
        "pd.col names a column without a lambda, so the expression reads as what it computes. \
         Write {text}, which gave an equal frame."
    );
    let fix = col
        .filter(|_| !has_comment(checker, lambda.range()))
        .map(|(_, import)| {
            checker.version_gated_edits(
                "pandas",
                &[3, 0],
                Edit::range_replacement(text, lambda.range()),
                import,
            )
        });
    checker.report_full(&RULE, RULE.severity, lambda.range(), message, fix);
}

/// Source of the lambda body, including its parentheses, with `pd.col("a")` for `d["a"]`.
fn on_columns<'a>(
    checker: &Checker<'a>,
    lambda: &'a ExprLambda,
    frame: &str,
    function: &str,
) -> String {
    let body = lambda.body.as_ref();
    let outer = range_in_parent(checker, body, lambda.into());
    let (text, _) = substitute(checker, body, |expr| {
        column_label(expr, frame).map(|label| format!("{function}({})", checker.slice(label)))
    });
    format!(
        "{}{text}{}",
        checker.slice(TextRange::new(outer.start(), body.start())),
        checker.slice(TextRange::new(body.end(), outer.end()))
    )
}

/// `"a"` in `frame["a"]`.
fn column_label<'a>(expr: &'a Expr, frame: &str) -> Option<&'a Expr> {
    let (value, label) = single_index(expr)?;
    (is_name(value, frame) && is_text(label) && !mentions_name(label, frame)).then_some(label)
}

fn is_text(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(_) | Expr::FString(_))
}

/// Returns `true` if `expr` means the same with `pd.col("a")` in place of each `frame["a"]`.
///
/// A `pd.col` expression records operators, attributes, calls and indexes. It raises where Python
/// needs a truth value, and pandas does not look for one inside a list or an f-string.
fn is_expression_of_columns(expr: &Expr, frame: &str) -> bool {
    if column_label(expr, frame).is_some() {
        return true;
    }
    if !mentions_name(expr, frame) {
        return !any_over_expr(expr, reads_other_frame) && !has_own_scope(expr);
    }
    let nested = |inner: &Expr| is_expression_of_columns(inner, frame);
    match expr {
        Expr::Attribute(attr) => nested(&attr.value),
        Expr::Subscript(subscript) => {
            !reads_other_frame(expr) && nested(&subscript.value) && nested(&subscript.slice)
        }
        // `np.log(d["a"])` stays, because a function can need the values of the column.
        Expr::Call(call) => {
            mentions_name(&call.func, frame)
                && nested(&call.func)
                && call
                    .arguments
                    .iter_source_order()
                    .all(|argument| nested(argument.value()))
        }
        Expr::UnaryOp(unary) => unary.op != UnaryOp::Not && nested(&unary.operand),
        Expr::BinOp(binary) => {
            !matches!(binary.op, Operator::LShift | Operator::RShift)
                && nested(&binary.left)
                && nested(&binary.right)
        }
        Expr::Compare(compare) => compare.as_single().is_some_and(|(left, op, right)| {
            is_value_comparison(*op) && nested(left) && nested(right)
        }),
        _ => false,
    }
}

/// Returns `true` for `other["x"]`, which can be another frame.
fn reads_other_frame(expr: &Expr) -> bool {
    match expr {
        Expr::Subscript(subscript) => match subscript.slice.as_ref() {
            Expr::Tuple(indexes) if !indexes.parenthesized => indexes.iter().any(is_text),
            index => is_text(index),
        },
        _ => false,
    }
}

fn has_own_scope(expr: &Expr) -> bool {
    binds_or_suspends(expr)
        || any_over_expr(expr, |inner| {
            matches!(
                inner,
                Expr::Lambda(_)
                    | Expr::ListComp(_)
                    | Expr::SetComp(_)
                    | Expr::DictComp(_)
                    | Expr::Generator(_)
            )
        })
}
