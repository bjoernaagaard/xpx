use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, ExprLambda, ExprSubscript, Operator, Stmt, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::edits::is_scalar_literal;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    binds_or_suspends, has_comment, is_name, is_value_comparison, isolated_module_member,
    mentions_name, qualified_in, range_in_parent, single_index, single_parameter, substitute,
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
    let proven_receiver = matches!(
        call.func.as_ref(),
        Expr::Attribute(attr) if is_proven_pandas_dataframe(checker, &attr.value)
    );
    for keyword in &call.arguments.keywords {
        if keyword.arg.is_some() {
            check_value(checker, &keyword.value, proven_receiver);
        }
    }
}

/// Check `df[lambda d: d["a"] > 2]` and `df.loc[lambda d: d["a"] > 2, "b"]`.
pub fn check_subscript<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let receiver = match subscript.value.as_ref() {
        Expr::Attribute(attr) if attr.attr.as_str() == "loc" => attr.value.as_ref(),
        other => other,
    };
    let proven_receiver = is_proven_pandas_dataframe(checker, receiver);
    match subscript.slice.as_ref() {
        Expr::Tuple(indexes) if !indexes.parenthesized => {
            for index in indexes {
                check_value(checker, index, proven_receiver);
            }
        }
        index => check_value(checker, index, proven_receiver),
    }
}

fn check_value<'a>(checker: &mut Checker<'a>, value: &'a Expr, proven_receiver: bool) {
    let Expr::Lambda(lambda) = value else {
        return;
    };
    let Some(frame) = single_parameter(lambda) else {
        return;
    };
    if !mentions_name(&lambda.body, frame) || !is_expression_of_columns(&lambda.body, frame) {
        return;
    }
    let col = isolated_module_member(checker, "pandas", "pd", "col");
    let function = col.as_ref().map_or("pd.col", |(function, _)| function);
    let text = on_columns(checker, lambda, frame, function);
    let message = format!(
        "pd.col names a column without a lambda, so the expression reads as what it computes. \
         Write {text}, which gave an equal frame."
    );
    let min_pandas = if proven_receiver && !in_exception_handler(checker) {
        safe_pd_col_floor(&lambda.body, frame)
    } else {
        None
    };
    let fix = col
        .filter(|_| !has_comment(checker, lambda.range()))
        .map(|(_, import)| {
            let edit = Edit::range_replacement(text, lambda.range());
            match min_pandas {
                Some(_) => Fix::safe_edits(edit, import.edit),
                None => Fix::unsafe_edits(edit, import.edit),
            }
            .isolate(import.isolation)
        });
    checker.report_full(
        RULE.since("3.0").optional_replacement(min_pandas),
        RULE.severity,
        lambda.range(),
        message,
        fix,
    );
}

/// Returns `true` when the current expression is inside a `try` or `with` statement, where
/// `except KeyError`, `contextlib.suppress(KeyError)`, or `assertRaises(KeyError)` distinguishes
/// `d["missing"]` (`KeyError`) from `pd.col("missing")` (`ValueError`).
fn in_exception_handler(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(|stmt| matches!(stmt, Stmt::Try(_) | Stmt::With(_)))
}

/// Returns `true` when `expr` is proven to be a `pandas.DataFrame` (never a `Series`, `Index`,
/// `TextFileReader`, or unrelated third-party frame).
fn is_proven_pandas_dataframe<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let direct = |candidate: &'a Expr| -> bool {
        let Expr::Call(call) = candidate else {
            return false;
        };
        let Some(qname) = qualified_in(checker, &call.func, "pandas") else {
            return false;
        };
        let ["pandas", name] = qname.segments() else {
            return false;
        };
        match *name {
            "DataFrame" | "merge" | "merge_asof" | "merge_ordered" | "pivot" | "pivot_table"
            | "crosstab" | "melt" | "read_parquet" | "read_feather" | "read_orc" | "read_xml"
            | "read_clipboard" => true,
            "read_csv" | "read_table" | "read_fwf" | "read_stata" => {
                !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
                    && call.arguments.find_keyword("chunksize").is_none()
                    && call.arguments.find_keyword("iterator").is_none()
            }
            "read_sql" | "read_sql_query" | "read_sql_table" => {
                !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
                    && !call.arguments.args.iter().any(Expr::is_starred_expr)
                    && call.arguments.args.len() <= 5
                    && call.arguments.find_keyword("chunksize").is_none()
                    && call.arguments.find_keyword("iterator").is_none()
            }
            "read_json" => !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
                && call.arguments.find_keyword("chunksize").is_none()
                && call.arguments.find_keyword("iterator").is_none()
                && call.arguments.find_keyword("typ").is_none_or(
                    |kw| matches!(&kw.value, Expr::StringLiteral(s) if s.value.to_str() == "frame"),
                ),
            _ => false,
        }
    };
    direct(expr) || checker.all_assignments_match(expr, direct)
}

/// Returns `true` when `expr` is provably a `pandas.Series` (not a scalar reduction like
/// `.max()`, `.size`, `.nunique()`, or `.iloc[0]`).
///
/// pandas' `Expression._with_op` calls `getattr(left, "__op__")(right)` directly without Python's
/// reflected-operator fallback, so a scalar active operand silently yields `NotImplemented`.
fn is_proven_series_expr(expr: &Expr, frame: &str) -> bool {
    if let Some(label) = column_label(expr, frame) {
        return matches!(label, Expr::StringLiteral(_));
    }
    match expr {
        Expr::UnaryOp(unary) => is_proven_series_expr(&unary.operand, frame),
        Expr::BinOp(binary) if !matches!(binary.op, Operator::MatMult) => {
            is_proven_series_expr(&binary.left, frame)
                || (!mentions_name(&binary.left, frame)
                    && is_proven_series_expr(&binary.right, frame))
        }
        Expr::Compare(compare) => compare.as_single().is_some_and(|(left, _, right)| {
            is_proven_series_expr(left, frame)
                || (!mentions_name(left, frame) && is_proven_series_expr(right, frame))
        }),
        Expr::Call(call) => {
            matches!(
                call.func.as_ref(),
                Expr::Attribute(attr)
                    if is_proven_series_expr(&attr.value, frame)
                        && matches!(
                            attr.attr.as_str(),
                            "abs"
                                | "astype"
                                | "bfill"
                                | "clip"
                                | "cummax"
                                | "cummin"
                                | "cumprod"
                                | "cumsum"
                                | "diff"
                                | "ffill"
                                | "fillna"
                                | "isna"
                                | "isnull"
                                | "mask"
                                | "notna"
                                | "notnull"
                                | "pct_change"
                                | "rank"
                                | "round"
                                | "shift"
                                | "where"
                        )
            )
        }
        _ => false,
    }
}

/// Returns the minimum pandas release required to safely promote a `pd.col` rewrite, or `None`
/// if eager evaluation, dynamic column labels, a scalar active operand, or an unsupported left
/// operand makes it unsafe.
///
/// `pd.col` added unary `+`/`-` in pandas 3.0.1 and `**`/`@` in pandas 3.0.2; a non-literal
/// external operand can change eager-vs-lazy evaluation order (e.g. walrus `k := 2`) or raise
/// `TypeError` (`series + pd.col("a")`), `"%s" % pd.col("a")` eagerly formats the `Expression`,
/// and scalar reductions like `d["t"].max() - d["t"]` or `0.5 - d["a"].size` produce
/// `NotImplemented` under `Expression._with_op`.
fn safe_pd_col_floor(expr: &Expr, frame: &str) -> Option<&'static [u64]> {
    if let Some(label) = column_label(expr, frame) {
        return matches!(label, Expr::StringLiteral(_)).then_some(&[3, 0]);
    }
    if !mentions_name(expr, frame) {
        return is_scalar_literal(expr).then_some(&[3, 0]);
    }
    let merge = |a: &'static [u64], b: &'static [u64]| if a >= b { a } else { b };
    match expr {
        // Dunder/private attributes (e.g. `__class__`, `_call`) resolve directly on `Expression`
        // rather than forwarding to the Series.
        Expr::Attribute(attr) => (!attr.attr.as_str().starts_with('_'))
            .then(|| safe_pd_col_floor(&attr.value, frame))
            .flatten(),
        Expr::Subscript(sub) => Some(merge(
            safe_pd_col_floor(&sub.value, frame)?,
            safe_pd_col_floor(&sub.slice, frame)?,
        )),
        Expr::Call(call) => {
            // Unpacking a deferred `pd.col` `Expression` (`*d["a"]` / `**d["limits"]`) triggers
            // eager iteration/mapping protocol before pandas evaluates the expression.
            if call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
                || call.arguments.args.iter().any(Expr::is_starred_expr)
            {
                return None;
            }
            let mut floor = safe_pd_col_floor(&call.func, frame)?;
            for arg in call.arguments.iter_source_order() {
                floor = merge(floor, safe_pd_col_floor(arg.value(), frame)?);
            }
            Some(floor)
        }
        Expr::UnaryOp(unary) => {
            let inner = safe_pd_col_floor(&unary.operand, frame)?;
            let op_floor: &'static [u64] = match unary.op {
                UnaryOp::UAdd | UnaryOp::USub => &[3, 0, 1],
                _ => &[3, 0],
            };
            Some(merge(inner, op_floor))
        }
        Expr::BinOp(binary) => {
            if mentions_name(&binary.left, frame) {
                if !is_proven_series_expr(&binary.left, frame) {
                    return None;
                }
            } else {
                if !is_scalar_literal(&binary.left) || !is_proven_series_expr(&binary.right, frame)
                {
                    return None;
                }
                // `str.__mod__` / `bytes.__mod__` eagerly format the `pd.col` `Expression` object
                // instead of delegating to `Expression.__rmod__`.
                if matches!(binary.op, Operator::Mod)
                    && matches!(
                        binary.left.as_ref(),
                        Expr::StringLiteral(_) | Expr::BytesLiteral(_)
                    )
                {
                    return None;
                }
            }
            let left = safe_pd_col_floor(&binary.left, frame)?;
            let right = safe_pd_col_floor(&binary.right, frame)?;
            let op_floor: &'static [u64] = match binary.op {
                Operator::Pow | Operator::MatMult => &[3, 0, 2],
                _ => &[3, 0],
            };
            Some(merge(merge(left, right), op_floor))
        }
        Expr::Compare(compare) => {
            let (left, _, right) = compare.as_single()?;
            if mentions_name(left, frame) {
                if !is_proven_series_expr(left, frame) {
                    return None;
                }
            } else if !is_scalar_literal(left) || !is_proven_series_expr(right, frame) {
                return None;
            }
            Some(merge(
                safe_pd_col_floor(left, frame)?,
                safe_pd_col_floor(right, frame)?,
            ))
        }
        _ => None,
    }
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
