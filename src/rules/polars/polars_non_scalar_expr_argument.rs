use ruff_python_ast::{Arguments, Expr, ExprAttribute};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{int_value, lists_every_argument, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-non-scalar-expr-argument",
    name: "polars-non-scalar-expr-argument",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use scalar arguments for Polars 2.2 expression slicing and top/bottom-k methods.",
};

pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute, args: &Arguments) {
    let method = attr.attr.as_str();
    let (first, second) = match method {
        "head" | "tail" | "limit" => ("n", None),
        "top_k" | "bottom_k" => ("k", None),
        "slice" => ("offset", Some("length")),
        _ => return,
    };
    if !lists_every_argument(args)
        || (method == "slice" && args.find_argument_value("offset", 0).is_none())
        || !is_direct_column(checker, &attr.value)
    {
        return;
    }

    let mut slots = [
        unique_argument(args, first, 0).map(|value| (first, value)),
        second.and_then(|name| unique_argument(args, name, 1).map(|value| (name, value))),
    ];
    // Keyword arguments can put length before offset.
    slots.sort_unstable_by_key(|slot| slot.map(|(_, value)| value.start()));
    for (parameter, value) in slots.into_iter().flatten() {
        if is_non_scalar_column(checker, value) {
            checker.report(
                &RULE,
                value.range(),
                format!(
                    "Polars 2.2 requires a scalar for {method}’s {parameter}. A one-row column is still a column. Use a literal or choose a scalar aggregation."
                ),
            );
        }
    }
}

fn unique_argument<'a>(args: &'a Arguments, name: &str, position: usize) -> Option<&'a Expr> {
    let mut keywords = args
        .keywords
        .iter()
        .filter(|keyword| keyword.arg.as_ref().is_some_and(|arg| arg == name));
    if keywords.next().is_some()
        && (args.find_positional(position).is_some() || keywords.next().is_some())
    {
        return None;
    }
    args.find_argument_value(name, position)
}

fn is_non_scalar_column(checker: &Checker<'_>, expr: &Expr) -> bool {
    let column = match method_call(expr) {
        Some((attr, args))
            if attr.attr.as_str() == "head"
                && args.keywords.is_empty()
                && matches!(&*args.args, [size] if int_value(size) == Some(1)) =>
        {
            attr.value.as_ref()
        }
        _ => expr,
    };
    is_direct_column(checker, column)
}

fn is_direct_column(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let ([Expr::StringLiteral(literal)], []) = (&*call.arguments.args, &*call.arguments.keywords)
    else {
        return false;
    };
    let name = literal.value.to_str();
    !(name.is_empty() || name == "*" || (name.starts_with('^') && name.ends_with('$')))
        && super::is_polars(checker, &call.func, "col")
}
