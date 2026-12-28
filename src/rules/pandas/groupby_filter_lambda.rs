use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, has_comment, is_name, is_repeatable, is_value_comparison, method_call,
    range_in_parent, report_rewrite, single_parameter, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-filter-lambda",
    name: "groupby-filter-lambda",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare `transform(\"size\")` with the limit instead of filtering group by group.",
};

/// Check a call to `filter`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(filter) = call.func.as_ref() else {
        return;
    };
    let (Some((groupby, keys)), [Expr::Lambda(lambda)], []) = (
        method_call(&filter.value),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let (Some(group), [Expr::StringLiteral(key)], []) = (
        single_parameter(lambda),
        keys.args.as_ref(),
        keys.keywords.as_ref(),
    ) else {
        return;
    };
    let Expr::Compare(test) = lambda.body.as_ref() else {
        return;
    };
    let [size, Expr::NumberLiteral(limit), ..] = test.operands.as_ref() else {
        return;
    };
    if groupby.attr.as_str() != "groupby"
        || !matches!(limit.value, Number::Int(_))
        || !is_length_of(checker, size, group)
    {
        return;
    }

    let frame = checker.slice(value_range(checker, groupby));
    let key = checker.slice(key);
    let limit = checker.slice(TextRange::new(
        range_in_parent(checker, size, test.into()).end(),
        test.end(),
    ));
    let text = format!("{frame}[{frame}.groupby({key})[{key}].transform(\"size\"){limit}]");
    let message = format!(
        "Compare transform(\"size\") with the limit instead of filtering group by group. Write \
         {text}."
    );
    // A chain such as `1 < size < 5` has no single truth value on a whole column.
    let can_fix = test
        .as_single()
        .is_some_and(|(_, op, _)| is_value_comparison(*op))
        && is_repeatable(&groupby.value)
        && !has_comment(checker, call.range());
    let rewrite = can_fix.then(|| Rewrite::from(text));
    report_rewrite(checker, &RULE, call, message, rewrite);
}

/// Returns `true` for `len(group)`.
fn is_length_of(checker: &Checker<'_>, expr: &Expr, group: &str) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    checker.semantic().match_builtin_expr(&call.func, "len")
        && call.arguments.keywords.is_empty()
        && matches!(call.arguments.args.as_ref(), [measured] if is_name(measured, group))
}
