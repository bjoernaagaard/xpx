use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprSubscript};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, is_missing, is_module_name, qualified_in, receiver_source,
    report_rewrite, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/lookup-per-row",
    name: "lookup-per-row",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Look a whole column up with `map` instead of one key per row.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let column = receiver_source(checker, site.call);
    if let Some((table, values)) = label_lookup(checker, lambda) {
        let text = format!("{column}.map({table}[{values}])");
        let message = format!(
            "This looks one key up in {table} per row, in Python. Look the whole column up at once \
             with {text}."
        );
        report_rewrite(
            checker,
            &RULE,
            site.call,
            message,
            Some(Rewrite::from(text)),
        );
    } else if let Some(codes) = dict_lookup(checker, lambda) {
        let text = format!("{column}.map({codes})");
        let message = format!(
            "This reads {codes} once per value, in Python. Pass the dict to map, as in {text}."
        );
        report_rewrite(
            checker,
            &RULE,
            site.call,
            message,
            Some(Rewrite::from(text)),
        );
    } else if any_over_expr(
        lambda.body,
        |expr| matches!(expr, Expr::Subscript(rows) if filters_by_key(rows, lambda)),
    ) {
        checker.report(
            &RULE,
            site.call.range(),
            "This filters a whole frame once per row to find one key. Index the table by the key \
             once and call map, or merge the two frames.",
        );
    }
}

/// Source of `table` and `"v"` in `lambda key: table.loc[key, "v"]`, also with `at`.
fn label_lookup<'a>(checker: &Checker<'a>, lambda: ValueLambda<'a>) -> Option<(&'a str, &'a str)> {
    let lookup = lambda.body.as_subscript_expr()?;
    let indexer = lookup.value.as_attribute_expr()?;
    let Expr::Tuple(indexes) = lookup.slice.as_ref() else {
        return None;
    };
    let [key, column] = indexes.elts.as_slice() else {
        return None;
    };
    // A slice or a list gives a row for each key, and `map` takes one value.
    let is_one_column = !matches!(column, Expr::Slice(_) | Expr::List(_) | Expr::Starred(_));
    (matches!(indexer.attr.as_str(), "loc" | "at")
        && !indexes.parenthesized
        && lambda.is_parameter(key)
        && is_one_column
        && !lambda.mentions_parameter(column)
        && !lambda.mentions_parameter(&indexer.value))
    .then(|| {
        (
            checker.slice(value_range(checker, indexer)),
            checker.slice(column),
        )
    })
}

/// Source of `codes` in `lambda key: codes.get(key)`, also with a missing value as the default.
fn dict_lookup<'a>(checker: &Checker<'a>, lambda: ValueLambda<'a>) -> Option<&'a str> {
    let (method, arguments) = super::method_call(lambda.body)?;
    let is_lookup = match arguments.args.as_ref() {
        [key] => lambda.is_parameter(key),
        [key, default] => lambda.is_parameter(key) && is_map_default(checker, default),
        _ => false,
    };
    (method.attr.as_str() == "get"
        && is_lookup
        && arguments.keywords.is_empty()
        && !lambda.mentions_parameter(&method.value)
        // `requests.get(url)`.
        && !is_module_name(checker, &method.value))
    .then(|| checker.slice(value_range(checker, method)))
}

/// Returns `true` for `None` and NaN, which `map` gives as NaN for an absent key.
fn is_map_default<'a>(checker: &Checker<'a>, default: &'a Expr) -> bool {
    default.is_none_literal_expr()
        || (is_missing(checker, default) && qualified_in(checker, default, "pandas").is_none())
}

/// Returns `true` for `table[table["k"] == key]` and `table.loc[key == table["k"], "v"]`.
fn filters_by_key(rows: &ExprSubscript, lambda: ValueLambda<'_>) -> bool {
    any_over_expr(&rows.slice, |expr| {
        let Expr::Compare(compare) = expr else {
            return false;
        };
        let (Some(first), Some(last)) = (compare.operands.first(), compare.operands.last()) else {
            return false;
        };
        (first.is_subscript_expr() && lambda.is_parameter(last))
            || (lambda.is_parameter(first) && last.is_subscript_expr())
    })
}
