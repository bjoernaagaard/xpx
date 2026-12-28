use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::PipelineAnalysis;

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/step-joins-existing-column",
    name: "step-joins-existing-column",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Do not join a column that an earlier pipeline step already added.",
};

const MESSAGE: &str = "A pipeline step joins a column that an earlier step added, so the join raises \"columns overlap\". Add each column in one step.";

pub fn check<'a>(checker: &mut Checker<'a>, analysis: &PipelineAnalysis<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    for &site in &analysis.joins_existing_hits {
        checker.report(&RULE, site, MESSAGE);
    }
}
