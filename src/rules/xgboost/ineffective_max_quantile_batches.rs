use super::{is_quantile, legacy_branch};
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::{is_integer_literal, lists_every_argument};
use ruff_diagnostics::Fix;
use ruff_python_ast::{ExprCall, Keyword};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/ineffective-max-quantile-batches",
    name: "ineffective-max-quantile-batches",
    pack: Pack::Xgboost,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "XGBoost 3.3 deprecated max_quantile_batches. It no longer limits GPU quantile batches.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, limit: &Keyword) {
    if limit.value.is_none_literal_expr()
        || !is_quantile(checker, call)
        || crate::rules::cvxpy::ambiguous_class_binding(checker, &call.func)
        || legacy_branch(checker, call, &["3.3", "3.3.0"])
    {
        return;
    }
    let args = &call.arguments;
    // Keep expressions with possible side effects and ambiguous argument lists intact.
    let fix = if is_integer_literal(&limit.value)
        && lists_every_argument(args)
        && !checker.indexer().comment_ranges().intersects(args.range())
        && args
            .iter_source_order()
            .next()
            .is_some_and(|first| first.start() < limit.start())
    {
        remove_keyword_argument(args, limit, checker.tokens(), checker.source()).map(Fix::safe_edit)
    } else {
        None
    };
    checker.report_fact(
        RULE.since("3.3.0").replacement(&[3, 3]),
        limit.range(),
        RULE.summary,
        fix,
        Evidence::note(limit.value.range(), "Explicit max_quantile_batches value"),
    );
}
