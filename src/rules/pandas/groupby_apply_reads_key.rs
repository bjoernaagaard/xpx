use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprLambda, ExprStringLiteral, Int, Number};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, is_name, method_call, single_index, single_parameter};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-apply-reads-key",
    name: "groupby-apply-reads-key",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Read the group key from `group.name`, because `groupby.apply` leaves out the key.",
};

/// Check a call to `apply`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(apply) = call.func.as_ref() else {
        return;
    };
    let Some((groupby, keys)) = method_call(&apply.value) else {
        return;
    };
    if groupby.attr.as_str() != "groupby" {
        return;
    }
    let Some((lambda, group, key)) = call.arguments.args.iter().find_map(|argument| {
        let lambda = argument.as_lambda_expr()?;
        let group = single_parameter(lambda)?;
        Some((lambda, group, key_read(&lambda.body, group, keys)?))
    }) else {
        return;
    };
    let message = format!(
        "groupby.apply no longer passes the grouping column {} to the function, so this lookup \
         raises KeyError. Read the group key from {group}.name instead.",
        checker.slice(key)
    );
    let fix = read_name(checker, lambda, group, keys);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// The key `"k"` of the first `group["k"]` in `body` that `keys` also holds.
fn key_read<'a>(body: &Expr, group: &str, keys: &'a Arguments) -> Option<&'a ExprStringLiteral> {
    let mut found = None;
    any_over_expr(body, |expr| {
        found = column_of(expr, group).and_then(|column| find_text(keys, column));
        found.is_some()
    });
    found
}

/// The column in `group["k"]`.
fn column_of<'a>(expr: &'a Expr, group: &str) -> Option<&'a str> {
    let (frame, label) = single_index(expr)?;
    is_name(frame, group)
        .then(|| label.as_string_literal_expr())
        .flatten()
        .map(|label| label.value.to_str())
}

/// The text literal with the value `wanted` anywhere in the arguments of `groupby`.
fn find_text<'a>(keys: &'a Arguments, wanted: &str) -> Option<&'a ExprStringLiteral> {
    keys.iter_source_order()
        .find_map(|argument| text_in(argument.value(), wanted))
}

fn text_in<'a>(expr: &'a Expr, wanted: &str) -> Option<&'a ExprStringLiteral> {
    match expr {
        Expr::StringLiteral(text) => (text.value.to_str() == wanted).then_some(text),
        Expr::List(list) => list.elts.iter().find_map(|elt| text_in(elt, wanted)),
        Expr::Tuple(tuple) => tuple.elts.iter().find_map(|elt| text_in(elt, wanted)),
        Expr::Subscript(subscript) => {
            text_in(&subscript.value, wanted).or_else(|| text_in(&subscript.slice, wanted))
        }
        Expr::Attribute(attr) => text_in(&attr.value, wanted),
        Expr::Call(call) => {
            text_in(&call.func, wanted).or_else(|| find_text(&call.arguments, wanted))
        }
        _ => None,
    }
}

/// Write `group.name` for every `group["k"].iloc[0]`.
///
/// This needs one key given as text, because the name of a group with more keys is a tuple. Any
/// other read of the key, such as `group["k"].nunique()`, would still raise.
fn read_name(
    checker: &Checker<'_>,
    lambda: &ExprLambda,
    group: &str,
    keys: &Arguments,
) -> Option<Fix> {
    let key = keys
        .find_argument_value("by", 0)?
        .as_string_literal_expr()?
        .value
        .to_str();
    let mut first_values: Vec<TextRange> = Vec::new();
    let mut reads = 0_usize;
    let is_rebound = any_over_expr(&lambda.body, |expr| {
        if let Some(read) = first_value(expr)
            && column_of(read, group) == Some(key)
        {
            first_values.push(expr.range());
        }
        reads += usize::from(column_of(expr, group) == Some(key));
        match expr {
            Expr::Lambda(inner) => inner
                .parameters
                .as_deref()
                .is_some_and(|parameters| parameters.includes(group)),
            Expr::Name(name) => name.id.as_str() == group && !name.ctx.is_load(),
            _ => false,
        }
    });
    if is_rebound
        || reads != first_values.len()
        || first_values
            .iter()
            .any(|range| has_comment(checker, *range))
    {
        return None;
    }
    let mut edits = first_values
        .into_iter()
        .map(|range| Edit::range_replacement(format!("{group}.name"), range));
    let first = edits.next()?;
    Some(Fix::unsafe_edits(first, edits))
}

/// The column in `column.iloc[0]`, `column.iat[0]` or `column.values[0]`.
fn first_value(expr: &Expr) -> Option<&Expr> {
    let (Expr::Attribute(attr), Expr::NumberLiteral(position)) = single_index(expr)? else {
        return None;
    };
    (matches!(attr.attr.as_str(), "iloc" | "iat" | "values")
        && matches!(&position.value, Number::Int(position) if *position == Int::ZERO))
    .then_some(attr.value.as_ref())
}
