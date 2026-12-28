use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, is_pandas_function, method_without_arguments, range_in_parent, receiver_source,
    report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/reindex-to-date-range",
    name: "reindex-to-date-range",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fill in missing times with `asfreq` instead of a reindex to a `date_range`.",
};

/// Check `ts.reindex(pd.date_range(ts.index.min(), ts.index.max(), freq="h"))`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(reindex), [Expr::Call(times)], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let ([start, end], [frequency]) = (
        times.arguments.args.as_ref(),
        times.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    if frequency.arg.as_deref() != Some("freq")
        || !is_index_bound(start, &reindex.value, "min")
        || !is_index_bound(end, &reindex.value, "max")
        || !is_pandas_function(checker, &times.func, "date_range")
    {
        return;
    }
    let text = format!(
        "{}.asfreq({})",
        receiver_source(checker, call),
        checker.slice(range_in_parent(checker, &frequency.value, frequency.into()))
    );
    let message = format!(
        "asfreq fills in the missing steps between the first and the last time. Write {text}."
    );
    report_rewrite(checker, &RULE, call, message, Some(Rewrite::from(text)));
}

/// Returns `true` for `frame.index.min()`, where `bound` is `min`.
fn is_index_bound(expr: &Expr, frame: &Expr, bound: &str) -> bool {
    method_without_arguments(expr).is_some_and(|(index, method)| {
        method == bound
            && matches!(
                index,
                Expr::Attribute(attr)
                    if attr.attr.as_str() == "index"
                        && ComparableExpr::from(&attr.value) == ComparableExpr::from(frame)
            )
    })
}
