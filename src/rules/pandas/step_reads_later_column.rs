use ruff_python_ast::ModModule;
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{PipelineAnalysis, range_without_decorators};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/step-reads-later-column",
    name: "step-reads-later-column",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Run the step that joins a column before any step that reads it.",
};

const MESSAGE: &str = "A pipeline step reads a column that a later step joins, so the read raises KeyError. Run the step that adds the column first.";

pub fn check<'a>(
    checker: &mut Checker<'a>,
    _module: &'a ModModule,
    analysis: &PipelineAnalysis<'a>,
) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let mut reported = FxHashSet::default();
    for hit in &analysis.reads_later_hits {
        let range = range_without_decorators(checker, hit.reading_step);
        if reported.insert(range) {
            checker.report(&RULE, range, MESSAGE);
        }
    }
}
