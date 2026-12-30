use ruff_text_size::TextRange;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/step-reads-later-column",
    name: "step-reads-later-column",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Run the step that joins a column before any step that reads it.",
};

/// Report the name of a step that `step_order` found to read a column too early.
pub(super) fn report(checker: &mut Checker<'_>, step: TextRange) {
    checker.report(
        &RULE,
        step,
        "A pipeline step reads a column that a later step joins, so the read raises KeyError. Run the step that adds the column first.",
    );
}
