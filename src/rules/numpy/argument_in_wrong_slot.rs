use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, Operator};
use ruff_text_size::Ranged;

use super::{argument_range, numpy_attr, resolves_to};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/argument-in-wrong-slot",
    name: "argument-in-wrong-slot",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass array shapes, sequences and quantiles in the intended argument slots.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    if matches!(name, "random" | "random_sample" | "rand" | "randn") {
        if !resolves_to(checker, &attr.value, "numpy")
            || !checker
                .semantic()
                .matches_qualified_name(&attr.value, &["numpy", "random"])
        {
            return;
        }
    } else if numpy_attr(checker, &call.func).is_none() {
        return;
    }
    let args = &call.arguments;
    // A starred argument may follow a keyword in source order. Grouping
    // such arguments into a tuple could put a keyword inside that tuple.
    if args.args.iter().any(Expr::is_starred_expr) {
        return;
    }
    let (message, fix) = match name {
        "linspace"
            if args
                .find_argument_value("num", 2)
                .is_some_and(non_integer_count) =>
        {
            (
                "linspace expects a whole number of values. Supply a count or use arange for a step.",
                None,
            )
        }
        "quantile" | "nanquantile"
            if args
                .find_argument_value("q", 1)
                .is_some_and(|q| percents(checker, q)) =>
        {
            let replacement = if name == "quantile" {
                "percentile"
            } else {
                "nanpercentile"
            };
            (
                "Quantiles range from 0 to 1. Use percentile for percentages.",
                Some(Fix::unsafe_edit(Edit::range_replacement(
                    replacement.to_owned(),
                    attr.attr.range(),
                ))),
            )
        }
        "rand" | "randn"
            if args.len() == 1 && matches!(args.args.first(), Some(Expr::Tuple(_))) =>
        {
            let tuple = &args.args[0];
            (
                "Pass each dimension as a separate argument.",
                (!super::has_comment(checker, args)).then(|| {
                    Fix::unsafe_edit(Edit::range_replacement(
                        checker.slice(tuple).to_owned(),
                        args.range(),
                    ))
                }),
            )
        }
        _ => {
            let Some((first, last, message)) = grouping(checker, call, name) else {
                return;
            };
            let start = argument_range(checker, first, args).start();
            let end = argument_range(checker, last, args).end();
            (
                message,
                Some(Fix::unsafe_edits(
                    Edit::insertion("(".to_owned(), start),
                    [Edit::insertion(")".to_owned(), end)],
                )),
            )
        }
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn grouping<'a>(
    checker: &Checker<'_>,
    call: &'a ExprCall,
    name: &str,
) -> Option<(&'a Expr, &'a Expr, &'static str)> {
    let args = &call.arguments;
    let positional = args.args.as_ref();
    if let ("vstack" | "hstack" | "dstack" | "column_stack", [first, .., last]) = (name, positional)
    {
        return Some((first, last, "Pass one sequence of arrays to stack."));
    }
    if !args.keywords.is_empty() {
        return None;
    }
    let shape = "Pass the shape as one tuple.";
    match (name, positional) {
        ("zeros" | "ones" | "empty", [a, b]) if integer(b) => Some((a, b, shape)),
        ("full", [a, b, c]) if integer(c) => Some((a, b, shape)),
        ("reshape", [_, b, c]) if integer(b) && integer(c) => Some((b, c, shape)),
        ("random" | "random_sample", [a, b]) => Some((a, b, shape)),
        ("concatenate" | "stack", [a, b]) if array(checker, b) => Some((
            a,
            b,
            "The second argument is the axis. Pass the arrays as one tuple.",
        )),
        _ => None,
    }
}

fn array(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::List(_) | Expr::Tuple(_) => true,
        Expr::Call(call) => numpy_attr(checker, &call.func).is_some_and(|a| {
            matches!(
                a.attr.as_str(),
                "array"
                    | "asarray"
                    | "zeros"
                    | "ones"
                    | "empty"
                    | "full"
                    | "arange"
                    | "linspace"
                    | "concatenate"
                    | "stack"
                    | "vstack"
                    | "hstack"
            )
        }),
        _ => false,
    }
}

fn integer(expr: &Expr) -> bool {
    matches!(expr,Expr::NumberLiteral(n) if matches!(n.value,Number::Int(_)))
}

fn non_integer_count(expr: &Expr) -> bool {
    matches!(expr,Expr::NumberLiteral(n) if matches!(n.value,Number::Float(_)))
        || matches!(expr,Expr::BinOp(op) if op.op==Operator::Div)
}

fn percents(checker: &Checker<'_>, expr: &Expr) -> bool {
    let percent = |v: &Expr| {
        if !v.is_number_literal_expr() {
            return false;
        }
        let text = checker.slice(v);
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        !whole.is_empty()
            && !whole.starts_with('0')
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
            && (whole != "1" || fraction.bytes().any(|b| b != b'0'))
    };
    match expr {
        Expr::List(l) => l.elts.iter().any(percent),
        Expr::Tuple(t) => t.elts.iter().any(percent),
        _ => percent(expr),
    }
}
