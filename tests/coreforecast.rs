use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn check(source: &str) -> xpx::FileCheckResult {
    let rules = RuleSet::from_selectors(&["coreforecast".to_string()], &[]).expect("valid pack");
    xpx::check_source(source, Path::new("sample.py"), &rules)
}

#[test]
fn boxcox_guerrero_detects_missing_none_nonpositive_and_respects_shadowing() {
    let source = "\
from coreforecast.scalers import LocalBoxCoxScaler

a = LocalBoxCoxScaler(method=\"guerrero\")
b = LocalBoxCoxScaler(\"guerrero\", season_length=0)
c = LocalBoxCoxScaler(\"guerrero\", season_length=-7)
d = LocalBoxCoxScaler(\"guerrero\", None)
ok1 = LocalBoxCoxScaler(method=\"guerrero\", season_length=24)
ok2 = LocalBoxCoxScaler(\"guerrero\", 12)
ok3 = LocalBoxCoxScaler(method=\"loglik\")
ok4 = LocalBoxCoxScaler(\"guerrero\", **opts)
ok_dyn = LocalBoxCoxScaler(\"guerrero\", season_length=-n)
ok_double_neg = LocalBoxCoxScaler(\"guerrero\", season_length=-(-7))

def shadowed(LocalBoxCoxScaler):
    return LocalBoxCoxScaler(method=\"guerrero\")
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 4, 5, 6]);
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.rule.id == "coreforecast/boxcox-guerrero-without-season-length")
    );
}

#[test]
fn indptr_missing_zero_handles_lists_tuples_parens_hex_shadowing_and_fix() {
    let source = "\
import numpy as np
from coreforecast.grouped_array import GroupedArray

a = GroupedArray(vals, np.array([3, 10]))
b = GroupedArray(vals, indptr=np.array((5, 12)))
c = GroupedArray(vals, np.array([(3), 10]))
ok1 = GroupedArray(vals, np.array([0, 3, 10]))
ok2 = GroupedArray(vals, np.array([-1, 3]))
ok_hex = GroupedArray(vals, np.array([0x10, 20]))

def shadowed(np, GroupedArray):
    return GroupedArray(vals, np.array([3, 10]))
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5, 6]);

    let (safe_out, safe_count) = apply_fixes(source, &res.diagnostics, false);
    assert_eq!(safe_count, 0);
    assert_eq!(safe_out, source);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("a = GroupedArray(vals, np.array([0, 3, 10]))"));
    assert!(fixed.contains("b = GroupedArray(vals, indptr=np.array((0, 5, 12)))"));
    assert!(fixed.contains("c = GroupedArray(vals, np.array([0, (3), 10]))"));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn local_robust_invalid_scale_autofixes_and_ignores_mlforecast_scaler() {
    let source = "\
from coreforecast.scalers import LocalRobustScaler as CfScaler
from mlforecast.target_transforms import LocalRobustScaler as MlScaler

a = CfScaler(scale=\"std\")
b = CfScaler(\"median\")
ok1 = CfScaler(scale=\"iqr\")
ok2 = CfScaler(\"mad\")
other = MlScaler(scale=\"std\")
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("a = CfScaler(scale=\"iqr\")"));
    assert!(fixed.contains("b = CfScaler(\"iqr\")"));
    assert!(check(&fixed).diagnostics.is_empty());
}
