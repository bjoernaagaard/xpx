use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, ExprDict, ExprStringLiteral};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_identifier, method_suffix_range, replacement, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/rename-after-agg",
    name: "rename-after-agg",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Name the result columns in `agg` instead of renaming them afterwards.",
};

/// Check `g.agg({"b": "mean"}).rename(columns={"b": "b_mean"})`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || call.arguments.find_keyword("columns").is_none() {
        return;
    }
    let Expr::Attribute(rename) = call.func.as_ref() else {
        return;
    };
    let Expr::Call(aggregate) = rename.value.as_ref() else {
        return;
    };
    let (Expr::Attribute(agg), [Expr::Dict(functions)], []) = (
        aggregate.func.as_ref(),
        aggregate.arguments.args.as_ref(),
        aggregate.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    // A list of functions gives two levels of column names, which named aggregation cannot.
    if !matches!(agg.attr.as_str(), "agg" | "aggregate")
        || functions.iter().any(|item| item.value.is_list_expr())
    {
        return;
    }
    // `(g.agg({...})).rename(...)` would lose one of its parentheses.
    let is_plain = value_range(checker, rename) == aggregate.range()
        && method_suffix_range(checker, call).is_some();
    let fix = is_plain
        .then(|| named_aggregation(checker, call, aggregate, functions))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Name the result columns in agg itself, as in agg(b_mean=(\"b\", \"mean\")), instead of \
         renaming them afterwards.",
        fix,
    );
}

/// `({"b": "mean"}).rename(columns={"b": "b_mean"})` -> `(b_mean=("b", "mean"))`, for one or two
/// columns that both dicts name in the same order.
fn named_aggregation(
    checker: &Checker<'_>,
    call: &ExprCall,
    aggregate: &ExprCall,
    functions: &ExprDict,
) -> Option<Fix> {
    let ([], [names]) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    let names = names.value.as_dict_expr()?;
    if !matches!(functions.len(), 1 | 2) || names.len() != functions.len() {
        return None;
    }
    let mut columns: Vec<&str> = Vec::new();
    let mut results: Vec<&str> = Vec::new();
    let mut arguments: Vec<String> = Vec::new();
    for (function, name) in functions.iter().zip(names) {
        let column = text(function.key.as_ref()?)?;
        let renamed = text(name.key.as_ref()?)?;
        let result = text(&name.value)?.value.to_str();
        let column_name = column.value.to_str();
        if renamed.value.to_str() != column_name
            || columns.contains(&column_name)
            || results.contains(&result)
            || !is_identifier(result)
            // `agg` and the groupby around it have parameters with these names.
            || matches!(result, "self" | "func" | "engine" | "engine_kwargs")
        {
            return None;
        }
        columns.push(column_name);
        results.push(result);
        arguments.push(format!(
            "{result}=({}, {})",
            checker.slice(column),
            checker.slice(text(&function.value)?)
        ));
    }
    replacement(
        checker,
        TextRange::new(aggregate.arguments.start(), call.end()),
        format!("({})", arguments.join(", ")),
    )
}

fn text(expr: &Expr) -> Option<&ExprStringLiteral> {
    expr.as_string_literal_expr()
}
