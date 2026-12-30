use ruff_text_size::TextRange;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/step-joins-existing-column",
    name: "step-joins-existing-column",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Do not join a column that an earlier pipeline step already added.",
};

/// Report the keyword that names a column that `step_order` found to be joined again.
pub(super) fn report(checker: &mut Checker<'_>, column: TextRange) {
    checker.report(
        &RULE,
        column,
        "A pipeline step joins a column that an earlier step added, so the join raises \"columns overlap\". Add each column in one step.",
    );
}
