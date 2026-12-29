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

#[test]
fn inductive_missing_cal_size_covers_positional_and_exemptions() {
    let source = "\
import venn_abers
from venn_abers import VennAbersCalibrator, VennAbersMultiClass, VennAbersRegressor

b1 = VennAbersCalibrator(estimator=clf, inductive=True, random_state=0)
b2 = VennAbersMultiClass(clf, cal_size=None, random_state=0)
b3 = venn_abers.VennAbersRegressor(estimator=reg, random_state=0)
ok1 = VennAbersCalibrator()
ok2 = VennAbersCalibrator(estimator=None)
ok3 = VennAbersCalibrator(estimator=clf, inductive=False, n_splits=5, random_state=0)
ok4 = VennAbersCalibrator(estimator=clf, cv=5, random_state=0)
ok5 = VennAbersCalibrator(estimator=clf, train_proper_size=0.8, random_state=0)
ok6 = VennAbersCalibrator(estimator=clf, **kwargs)
";
    let rule_set = va_rule("venn_abers/inductive-missing-cal-size");
    let res = xpx::check_source(source, Path::new("cal.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5, 6]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 3);
    assert!(fixed.contains("cal_size=0.2"));
    let after = xpx::check_source(&fixed, Path::new("cal.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn stratify_without_shuffle_handles_explicit_and_default_false() {
    let source = "\
from venn_abers import VennAbersCalibrator, VennAbersCV, VennAbersMultiClass

s1 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, shuffle=False, stratify=y_train)
s2 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, stratify=y_train)
s3 = VennAbersMultiClass(estimator=clf, inductive=True, cal_size=0.2, stratify=y_train, random_state=7)
ok1 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, stratify=y_train, random_state=0)
ok2 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, shuffle=True, stratify=y_train, random_state=0)
ok3 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, stratify=None)
ok4 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, stratify=y_train, **kwargs)
";
    let rule_set = va_rule("venn_abers/stratify-without-shuffle");
    let res = xpx::check_source(source, Path::new("cal.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 4, 5]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 3);
    assert!(fixed.contains("shuffle=True, stratify=y_train, random_state=0)"));
    assert!(fixed.contains("cal_size=0.2, stratify=y_train, shuffle=True, random_state=0)"));
    assert!(fixed.contains("stratify=y_train, random_state=7, shuffle=True)"));
    let after = xpx::check_source(&fixed, Path::new("cal.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn unseeded_calibration_split_covers_both_variants_and_fixes() {
    let source = "\
from venn_abers import VennAbersCalibrator, VennAbersCV, VennAbersMultiClass, VennAbersRegressor

u1 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2)
u2 = VennAbersRegressor(reg, inductive=False, n_splits=5, random_state=None)
u3 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, shuffle=True)
u4 = VennAbersMultiClass(estimator=clf, inductive=False, n_splits=5, shuffle=True, random_state=None)
ok1 = VennAbersCalibrator()
ok2 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, shuffle=False)
ok3 = VennAbersCalibrator(estimator=clf, cv=5)
ok4 = VennAbersCV(estimator=clf, inductive=False, n_splits=5)
ok5 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, random_state=42)
ok6 = VennAbersCalibrator(estimator=clf, **kwargs)
";
    let rule_set = va_rule("venn_abers/unseeded-calibration-split");
    let res = xpx::check_source(source, Path::new("cal.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 4, 5, 6]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 4);
    assert!(fixed.contains("random_state=0)"));
    let after = xpx::check_source(&fixed, Path::new("cal.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn venn_abers_on_training_rows_covers_fit_predict_calc_and_shadowing() {
    let source = "\
import venn_abers
from venn_abers import VennAbers, VennAbersCalibrator, calc_p0p1

def cases(p_train, p_fit, p_cal, y_train, y_cal, p_test, other_model):
    va = VennAbers()
    va.fit(p_train, y_train)
    VennAbers().fit(p_cal=p_fit, y_cal=y_train)
    manual = VennAbersCalibrator()
    manual.predict_proba(p_cal=p_train, y_cal=y_train, p_test=p_test)
    manual.predict(p_cal=training_probs, y_cal=y_train, p_test=p_test)
    calc_p0p1(p_train, y_train)
    venn_abers.calc_p0p1(p_cal=p_trn, y_cal=y_train)

    other_model.fit(p_train, y_train)
    va.fit(p_cal, y_cal)
    va.fit(p_train_cal, y_cal)
    manual.predict_proba(p_cal=p_oof, y_cal=y_cal, p_test=p_test)
    calc_p0p1(p_val, y_cal)

def shadowed(p_train, y_train):
    va = VennAbers()
    def inner(va):
        va.fit(p_train, y_train)
    return inner
";
    let rule_set = va_rule("venn_abers/venn-abers-on-training-rows");
    let res = xpx::check_source(source, Path::new("cal.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![6, 7, 9, 10, 11, 12]);
}
