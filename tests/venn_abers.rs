use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn va_rule(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid venn_abers rule selector")
}

#[test]
fn cross_missing_n_splits_detects_missing_and_none_and_fixes() {
    let source = "\
import venn_abers
from venn_abers import VennAbersCalibrator, VennAbersCV, VennAbersMultiClass, VennAbersRegressor

c1 = VennAbersCalibrator(estimator=clf, inductive=False, random_state=0)
c2 = VennAbersMultiClass(estimator=clf, inductive=False, n_splits=None, random_state=0)
c3 = VennAbersCV(estimator=clf, inductive=False)
c4 = venn_abers.VennAbersRegressor(estimator=reg, inductive=False, random_state=0)
ok1 = VennAbersCalibrator(estimator=clf, inductive=False, n_splits=5, random_state=0)
ok2 = VennAbersCalibrator(estimator=clf, inductive=False, **kwargs)
ok3 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, random_state=0)
";
    let rule_set = va_rule("venn_abers/cross-missing-n-splits");
    let res = xpx::check_source(source, Path::new("cal.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5, 6, 7]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 4);
    assert!(fixed.contains("n_splits=5, random_state=0"));
    let after = xpx::check_source(&fixed, Path::new("cal.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}
