use ruff_python_ast::{ArgOrKeyword, Arguments, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/unstack-without-fill",
    name: "unstack-without-fill",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `fill_value=0` when you unstack counts, because a pair without rows counts 0.",
};

/// Check `df.groupby(["a", "b"]).size().unstack()`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(unstack) = call.func.as_ref() else {
        return;
    };
    let gives_counts = method_call(&unstack.value).is_some_and(|(counts, _)| {
        matches!(
            counts.attr.as_str(),
            "size" | "count" | "value_counts" | "nunique"
        )
    });
    if !gives_counts || !omits_fill_value(&call.arguments) {
        return;
    }
    let fix = append_argument(checker, &call.arguments, "fill_value=0");
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "A pair without rows comes back as a missing value, which turns the int64 counts into \
         float64. The count of such a pair is 0. Pass fill_value=0, which kept the columns int64.",
        fix,
    );
}

/// Returns `true` for `unstack()` and for `unstack` with one argument that is not `fill_value`.
///
/// A second positional argument is `fill_value`, and `*args` or `**kwargs` can hold it.
fn omits_fill_value(arguments: &Arguments) -> bool {
    let mut arguments = arguments.iter_source_order();
    match (arguments.next(), arguments.next()) {
        (None, _) => true,
        (Some(ArgOrKeyword::Arg(level)), None) => !level.is_starred_expr(),
        (Some(ArgOrKeyword::Keyword(keyword)), None) => keyword
            .arg
            .as_ref()
            .is_some_and(|name| name.as_str() != "fill_value"),
        _ => false,
    }
}
