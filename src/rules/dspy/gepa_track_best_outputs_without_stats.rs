use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/gepa-track-best-outputs-without-stats",
    name: "gepa-track-best-outputs-without-stats",
    pack: Pack::Dspy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `track_stats=True` when `dspy.GEPA` sets `track_best_outputs=True`.",
};

const MESSAGE: &str = "dspy.GEPA(track_best_outputs=True) requires track_stats=True and raises AssertionError when track_stats is omitted or False.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(best_kw) = call.arguments.find_keyword("track_best_outputs") else {
        return;
    };
    if !matches!(best_kw.value, Expr::BooleanLiteral(ref lit) if lit.value) {
        return;
    }

    let stats_kw = call.arguments.find_keyword("track_stats");
    if stats_kw.is_some_and(|kw| matches!(kw.value, Expr::BooleanLiteral(ref lit) if lit.value)) {
        return;
    }

    let edit = match stats_kw {
        Some(kw) => (!checker
            .indexer()
            .comment_ranges()
            .intersects(kw.value.range()))
        .then(|| Edit::range_replacement("True".to_string(), kw.value.range())),
        None => append_keyword_without_comments(checker, &call.arguments, "track_stats=True"),
    };

    if let Some(edit) = edit {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
