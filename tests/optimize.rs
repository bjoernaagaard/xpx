use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["optimize/repeated-mask".to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

fn apply_unsafe(source: &str) -> String {
    let diags = check(source);
    assert_eq!(
        apply_fixes(source, &diags, false).1,
        0,
        "must be unsafe fix"
    );
    let (fixed, applied) = apply_fixes(source, &diags, true);
    assert!(applied > 0, "expected unsafe fix to apply:\n{source}");
    assert!(
        check(&fixed).is_empty(),
        "fix should clear diagnostics:\n{fixed}"
    );
    fixed
}

#[test]
fn repeated_mask_reports_and_hoists_in_straight_line_block() {
    let before = "\
def repeated_filter(frame):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    let diags = check(before);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].location.line.get(), 2);

    let after = apply_unsafe(before);
    assert_eq!(
        after,
        "\
def repeated_filter(frame):
    mask = frame[\"a\"] > 1
    low = frame[mask][\"b\"].sum()
    high = frame[mask][\"c\"].sum()
    return low + high
"
    );
}

#[test]
fn repeated_mask_respects_existing_mask_name_and_three_occurrences() {
    let before = "\
def triple(frame, mask):
    a = frame[frame[\"x\"] > 0][\"a\"].sum()
    b = frame[frame[\"x\"] > 0][\"b\"].mean()
    c = frame[frame[\"x\"] > 0][\"c\"].max()
    return a + b + c + mask
";
    let after = apply_unsafe(before);
    assert!(after.contains("    mask_2 = frame[\"x\"] > 0\n"), "{after}");
    assert_eq!(after.matches("frame[mask_2]").count(), 3, "{after}");
}

#[test]
fn repeated_mask_handles_bitwise_masks_and_loc_and_reductions() {
    let bitwise = "\
def f(frame):
    a = frame[(frame[\"a\"] > 1) & (frame[\"b\"] < 5)][\"x\"].sum()
    b = frame[(frame[\"a\"] > 1) & (frame[\"b\"] < 5)][\"y\"].sum()
    return a + b
";
    assert_eq!(check(bitwise).len(), 1);
    let fixed_bitwise = apply_unsafe(bitwise);
    assert!(fixed_bitwise.contains("mask = (frame[\"a\"] > 1) & (frame[\"b\"] < 5)"));

    let loc_src = "\
def f(frame):
    a = frame.loc[frame[\"a\"] > 1, \"x\"].sum()
    b = frame.loc[frame[\"a\"] > 1, \"y\"].sum()
    return a + b
";
    assert_eq!(check(loc_src).len(), 1);
    let _ = apply_unsafe(loc_src);

    let reduction_src = "\
def f(frame):
    count = (frame[\"a\"] > 1).sum()
    share = (frame[\"a\"] > 1).mean()
    return count, share
";
    assert_eq!(check(reduction_src).len(), 1);
    let _ = apply_unsafe(reduction_src);
}

#[test]
fn repeated_mask_does_not_cross_branches_or_compound_blocks() {
    let if_else = "\
def f(frame, flag):
    if flag:
        return frame[frame[\"a\"] > 1][\"b\"].sum()
    else:
        return frame[frame[\"a\"] > 1][\"c\"].sum()
";
    assert!(check(if_else).is_empty());

    let across_if = "\
def f(frame, flag):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    if flag:
        pass
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    assert!(check(across_if).is_empty());

    // Inside one single branch arm, repeated masks are still reported.
    let inside_arm = "\
def f(frame, flag):
    if flag:
        low = frame[frame[\"a\"] > 1][\"b\"].sum()
        high = frame[frame[\"a\"] > 1][\"c\"].sum()
        return low + high
    return 0
";
    assert_eq!(check(inside_arm).len(), 1);
}

#[test]
fn repeated_mask_invalidates_on_writes_aliases_and_mutating_calls() {
    let direct_write = "\
def f(frame):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    frame = frame.dropna()
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    assert!(check(direct_write).is_empty());

    let subscript_write = "\
def f(frame):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    frame[\"a\"] = 0
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    assert!(check(subscript_write).is_empty());

    let alias_write = "\
def f(frame, alias):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    alias[\"a\"] = 0
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    assert!(check(alias_write).is_empty());

    let view_write = "\
def f(arr):
    view = arr[:]
    a = arr[arr > 0].sum()
    view[0] = -1
    b = arr[arr > 0].mean()
    return a + b
";
    assert!(check(view_write).is_empty());

    let mutating_call = "\
def f(frame, mutate):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    mutate(frame)
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    assert!(check(mutating_call).is_empty());

    let inplace_call = "\
def f(frame):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    frame.fillna(0, inplace=True)
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    assert!(check(inplace_call).is_empty());

    let scalar_if = "\
def f(x):
    if x > 0:
        return 1
    if x > 0:
        return 2
    return 0
";
    assert!(check(scalar_if).is_empty());
}
