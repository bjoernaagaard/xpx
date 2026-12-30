use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprLambda, ExprTuple};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    ValueLambda, has_comment, is_elementwise, is_repeatable_receiver, last_argument_range,
    lists_every_argument, method_call, method_without_arguments, replacement, single_parameter,
    substitute, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/named-agg-lambda",
    name: "named-agg-lambda",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Name a built-in reduction of a computed column in a pair of named aggregation.",
};

/// The reductions that a groupby computes like the method of a column.
const REDUCTIONS: &[&str] = &[
    "all", "any", "count", "max", "mean", "median", "min", "nunique", "prod", "std", "sum", "var",
];

/// Check `agg(share=("load", lambda v: (v <= 1).mean()))`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    for keyword in &call.arguments.keywords {
        let (Some(name), Expr::Tuple(pair)) = (keyword.arg.as_deref(), &keyword.value) else {
            continue;
        };
        for lambda in pair.iter().filter_map(Expr::as_lambda_expr) {
            let fix = named_reduction(checker, call, name, pair, lambda);
            checker.report_full(
                &RULE,
                RULE.severity,
                lambda.range(),
                "This lambda runs in Python once per group. Compute its expression as a column \
                 before the groupby, and name a built-in reduction in the pair, as in \
                 agg(share=(\"near\", \"mean\")).",
                fix,
            );
        }
    }
}

/// `df.assign(share=df["load"] <= 1).groupby("k").agg(share=("share", "mean"))`.
///
/// The computed column gets the name of the result, which is a valid keyword and which the call
/// must not read for anything else.
fn named_reduction<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    name: &str,
    pair: &'a ExprTuple,
    lambda: &'a ExprLambda,
) -> Option<Fix> {
    let [column @ Expr::StringLiteral(label), Expr::Lambda(_)] = pair.elts.as_slice() else {
        return None;
    };
    let value = ValueLambda {
        parameter: single_parameter(lambda)?,
        body: &lambda.body,
    };
    let (reduced, reduction) = method_without_arguments(value.body)?;
    if !REDUCTIONS.contains(&reduction) {
        return None;
    }
    if value.is_parameter(reduced) {
        return replacement(checker, lambda.range(), format!("\"{reduction}\""));
    }
    let is_parameter = |expr: &'a Expr| value.is_parameter(expr);
    if !value.mentions_parameter(reduced)
        || !is_elementwise(checker, reduced, value, &is_parameter)
        || has_comment(checker, pair.range())
    {
        return None;
    }

    let (groupby, keys) = method_call(&call.func.as_attribute_expr()?.value)?;
    let reads_name = call.arguments.iter_source_order().any(|argument| {
        argument.value().range() != pair.range() && mentions_text(argument.value(), name)
    });
    if groupby.attr.as_str() != "groupby" || reads_name || !has_literal_keys(keys, name) {
        return None;
    }
    let (frame, prefix, suffix, position) = match method_call(&groupby.value) {
        // The fix for another pair of this call already added a column.
        Some((assign, columns)) if assign.attr.as_str() == "assign" => {
            let replaces_column = columns.keywords.iter().any(|keyword| {
                matches!(keyword.arg.as_deref(), Some(other) if other == name || other == label.value.to_str())
            });
            if replaces_column || !lists_every_argument(columns) {
                return None;
            }
            let end = last_argument_range(checker, columns)?.end();
            (&assign.value, ", ", "", end)
        }
        _ => {
            let end = value_range(checker, groupby).end();
            (&groupby.value, ".assign(", ")", end)
        }
    };
    if !is_repeatable_receiver(frame) {
        return None;
    }
    let source = format!(
        "{}[{}]",
        checker.slice(frame.as_ref()),
        checker.slice(column)
    );
    let (computed, _) = substitute(checker, reduced, |expr| {
        value.is_parameter(expr).then(|| source.clone())
    });
    Some(Fix::unsafe_edits(
        Edit::insertion(format!("{prefix}{name}={computed}{suffix}"), position),
        [Edit::range_replacement(
            format!("(\"{name}\", \"{reduction}\")"),
            pair.range(),
        )],
    ))
}

/// Returns `true` if the arguments of `groupby` are written out and none of them is `name`.
fn has_literal_keys(keys: &Arguments, name: &str) -> bool {
    lists_every_argument(keys)
        && keys.iter_source_order().all(|argument| {
            let value = argument.value();
            let is_literal = match value {
                Expr::List(list) => list.iter().all(Expr::is_string_literal_expr),
                _ => value.is_literal_expr(),
            };
            is_literal && !mentions_text(value, name)
        })
}

fn mentions_text(expr: &Expr, text: &str) -> bool {
    any_over_expr(
        expr,
        |inner| matches!(inner, Expr::StringLiteral(found) if found.value.to_str() == text),
    )
}
