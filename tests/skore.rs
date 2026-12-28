use std::path::Path;

use xpx::registry::RuleSet;

fn skore_rule(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid skore rule selector")
}

#[test]
fn comparison_report_too_few_covers_lists_dicts_and_splats() {
    let source = "\
import skore
from skore import ComparisonReport, compare

ComparisonReport([])
ComparisonReport([rep_a])
compare(reports={})
skore.compare(reports={\"a\": rep_a})
ComparisonReport([*reps])
compare({**report_map})
ComparisonReport([rep_a, rep_b])
compare({\"a\": rep_a, \"b\": rep_b})
";
    let rule_set = skore_rule("skore/comparison-report-too-few");
    let res = xpx::check_source(source, Path::new("reports.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5, 6, 7]);
}
