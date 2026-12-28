use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_module_name, is_pandas_function, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/merge-without-on",
    name: "merge-without-on",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Name the keys of a merge with `on=` instead of joining on every shared column.",
};

/// Check `left.merge(right)` and `pd.merge(left, right)`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(merge) = call.func.as_ref() else {
        return;
    };
    let arguments = &call.arguments;
    let position = if is_pandas_function(checker, &call.func, "merge") {
        1
    } else if is_module_name(checker, &merge.value) {
        // `heapq.merge(first, second)`.
        return;
    } else {
        0
    };
    let names_key = arguments.find_argument_value("on", position + 2).is_some()
        || ["left_on", "right_on", "left_index", "right_index"]
            .iter()
            .any(|keyword| arguments.find_keyword(keyword).is_some());
    let is_cross = matches!(
        arguments.find_argument_value("how", position + 1),
        Some(Expr::StringLiteral(how)) if how.value.to_str() == "cross"
    );
    // `*args` and `**kwargs` can hold the key, and a merge without another frame is not one of pandas.
    if names_key
        || is_cross
        || !lists_every_argument(arguments)
        || arguments.find_argument_value("right", position).is_none()
    {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        "Without on=, merge joins on every column name the two frames share, so a new shared \
         column changes the join. Name the keys with on=.",
    );
}
