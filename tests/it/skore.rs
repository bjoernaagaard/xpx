use std::path::Path;

use xpx::diagnostic::apply_fixes;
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

#[test]
fn confusion_matrix_data_source_both_detects_and_fixes() {
    let source = "\
import skore

cm_bad_double = report.metrics.confusion_matrix(data_source=\"both\")
cm_bad_single = report.metrics.confusion_matrix(data_source='both')
cm_good_test = report.metrics.confusion_matrix(data_source=\"test\")
cm_good_train = report.metrics.confusion_matrix(data_source=\"train\")
";
    let rule_set = skore_rule("skore/confusion-matrix-data-source-both");
    let res = xpx::check_source(source, Path::new("reports.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 4]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 2);
    assert!(
        fixed.contains("cm_bad_double = report.metrics.confusion_matrix(data_source=\"test\")")
    );
    assert!(
        fixed.contains("cm_bad_single = report.metrics.confusion_matrix(data_source=\"test\")")
    );
    let after = xpx::check_source(&fixed, Path::new("reports.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn deprecated_data_analyze_replaces_with_safe_fix() {
    let source = "\
import skore

summary = report.data.analyze()
summary_args = report.data.analyze(data_source=\"test\")
good = report.data.summarize()
other = report.analyze()
";
    let rule_set = skore_rule("skore/deprecated-data-analyze");
    let res = xpx::check_source(source, Path::new("reports.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 4]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, false);
    assert_eq!(applied, 2);
    assert!(fixed.contains("summary = report.data.summarize()"));
    assert!(fixed.contains("summary_args = report.data.summarize(data_source=\"test\")"));
    let after = xpx::check_source(&fixed, Path::new("reports.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn evaluate_invalid_string_splitter_detects_and_fixes() {
    let source = "\
import skore
from skore import evaluate

r1 = evaluate(est, X, y, splitter=\"kfold\")
r2 = skore.evaluate(est, X, y, splitter='stratified')
r3 = evaluate(est, X, y, splitter=\"prefit\")
r4 = skore.evaluate(est, X, y, splitter=5)
r5 = skore.evaluate(est, X, y, splitter=0.2)
";
    let rule_set = skore_rule("skore/evaluate-invalid-string-splitter");
    let res = xpx::check_source(source, Path::new("reports.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 2);
    assert!(fixed.contains("r1 = evaluate(est, X, y, splitter=\"prefit\")"));
    assert!(fixed.contains("r2 = skore.evaluate(est, X, y, splitter=\"prefit\")"));
    let after = xpx::check_source(&fixed, Path::new("reports.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn metrics_frame_verbose_flat_index_detects_and_fixes() {
    let source = "\
import skore

bad = report.metrics.summarize().frame(verbose_name=True, flat_index=True)
good_a = report.metrics.summarize().frame(verbose_name=False, flat_index=True)
good_b = report.metrics.summarize().frame(verbose_name=True, flat_index=False)
good_c = report.metrics.summarize().frame(flat_index=True)
";
    let rule_set = skore_rule("skore/metrics-frame-verbose-flat-index");
    let res = xpx::check_source(source, Path::new("reports.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 1);
    assert!(
        fixed.contains(
            "bad = report.metrics.summarize().frame(verbose_name=False, flat_index=True)"
        )
    );
    let after = xpx::check_source(&fixed, Path::new("reports.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn audit4b_deprecated_data_analyze_withholds_safe_fix_for_unrelated_import() {
    let source = "\
import skore
import other_lib

client = other_lib.Client()
client.data.analyze()
";
    let rule_set = skore_rule("skore/deprecated-data-analyze");
    let res = xpx::check_source(source, Path::new("reports.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());
}
