use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{add_argument, lists_every_argument, method_suffix_range, single_index};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-then-reset-index",
    name: "groupby-then-reset-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `as_index=False` to `groupby` instead of resetting the index afterwards.",
};

/// Check a call to `reset_index`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !call.arguments.is_empty() {
        return;
    }
    let Some(groupby) = aggregated_groupby(call) else {
        return;
    };
    if any_over_expr(&call.func, sets_as_index) {
        return;
    }
    let fix = lists_every_argument(&groupby.arguments)
        .then(|| {
            let reset = method_suffix_range(checker, call)?;
            add_argument(checker, groupby, "as_index=False", reset)
        })
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Pass as_index=False to groupby instead of resetting the index afterwards.",
        fix,
    );
}

/// `df.groupby("k")` in `df.groupby("k")["a"].sum().reset_index()`.
fn aggregated_groupby(reset: &ExprCall) -> Option<&ExprCall> {
    let aggregation = reset.func.as_attribute_expr()?.value.as_call_expr()?;
    let method = aggregation.func.as_attribute_expr()?;
    if !matches!(
        method.attr.as_str(),
        "sum"
            | "mean"
            | "min"
            | "max"
            | "median"
            | "std"
            | "var"
            | "count"
            | "nunique"
            | "prod"
            | "first"
            | "last"
    ) {
        return None;
    }
    let grouped = single_index(&method.value).map_or(&*method.value, |(grouped, _)| grouped);
    let groupby = grouped.as_call_expr()?;
    (groupby.func.as_attribute_expr()?.attr.as_str() == "groupby" && !groupby.arguments.is_empty())
        .then_some(groupby)
}

fn sets_as_index(expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if call.arguments.find_keyword("as_index").is_some())
}
