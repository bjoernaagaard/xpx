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

    let scalar_straight_line = "\
def f(x):
    a = x > 0
    b = x > 0
    return a, b
";
    assert!(check(scalar_straight_line).is_empty());

    // Plain Python string/regex/math calls must not trigger mask diagnostics.
    let plain_python = "\
import math

def f(path, pat, x):
    a = path.startswith(\"/\")
    b = path.startswith(\"/\")
    c = pat.match(path)
    d = pat.match(path)
    e = math.isnan(x)
    g = math.isnan(x)
    return a, b, c, d, e, g
";
    assert!(check(plain_python).is_empty());
}

#[test]
fn repeated_mask_council_autofix_and_mutation_regressions() {
    // Multiline mask is parenthesized when hoisted so autofix stays valid Python.
    let multiline = "\
def f(frame):
    low = frame[
        (frame[\"a\"] > 1)
        & (frame[\"b\"] < 5)
    ][\"x\"].sum()
    high = frame[
        (frame[\"a\"] > 1)
        & (frame[\"b\"] < 5)
    ][\"y\"].sum()
    return low + high
";
    let fixed_ml = apply_unsafe(multiline);
    assert!(fixed_ml.contains("mask = (\n") || fixed_ml.contains("mask = ((frame[\"a\"] > 1)"));

    // Comment inside second occurrence withholds the fix rather than deleting the comment.
    let comment_in_second = "\
def f(frame):
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    high = frame[
        frame[\"a\"]  # keep threshold note
        > 1
    ][\"c\"].sum()
    return low + high
";
    let comment_diags = check(comment_in_second);
    assert_eq!(comment_diags.len(), 1);
    assert!(comment_diags[0].fix.is_none());

    // Same-statement walrus or mutating call before mask withholds hoisting.
    let walrus_before = "\
def f(x):
    return (z := x), z[z > 0].sum(), z[z > 0].mean()
";
    let walrus_diags = check(walrus_before);
    assert_eq!(walrus_diags.len(), 1);
    assert!(walrus_diags[0].fix.is_none());

    // Whole assigned mutable mask withholds fix to avoid aliasing two arrays.
    let whole_assign = "\
def f(x):
    a = x.isna()
    b = x.isna()
    return a, b
";
    let assign_diags = check(whole_assign);
    assert_eq!(assign_diags.len(), 1);
    assert!(assign_diags[0].fix.is_none());

    // `global mask` reserves `mask` and chooses `mask_2`.
    let global_mask = "\
def f(frame):
    global mask
    low = frame[frame[\"a\"] > 1][\"b\"].sum()
    high = frame[frame[\"a\"] > 1][\"c\"].sum()
    return low + high
";
    let fixed_global = apply_unsafe(global_mask);
    assert!(
        fixed_global.contains("mask_2 = frame[\"a\"] > 1"),
        "{fixed_global}"
    );

    // Mutations that must invalidate tracked masks:
    for clean in [
        // Tracked container mutated via append
        "\
def f(df):
    seen = []
    a = df[df[\"x\"].isin(seen)][\"a\"].sum()
    seen.append(1)
    b = df[df[\"x\"].isin(seen)][\"b\"].sum()
    return a + b
",
        // In-place AugAssign on aliased view
        "\
def f(arr):
    view = arr[:]
    a = arr[arr > 0].sum()
    view += 1
    b = arr[arr > 0].mean()
    return a + b
",
        // Positional `out` ufunc and inplace `where`
        "\
import numpy as np

def f(x, y):
    a = x[x > 0].sum()
    np.sqrt(y, x)
    b = x[x > 0].mean()
    return a + b
",
        "\
def f(x):
    a = x[x > 0].sum()
    x.where(x > 0, 5, inplace=True)
    b = x[x > 0].mean()
    return a + b
",
        // F-string interpolation and lambda default mutations
        "\
def f(x, mutate):
    a = x[x > 0].sum()
    _ = f\"{mutate(x)}\"
    b = x[x > 0].mean()
    return a + b
",
        "\
def f(x):
    a = x[x > 0].sum()
    fn = lambda v=x.fill(4): v
    b = x[x > 0].mean()
    return a + b, fn
",
        // Locally shadowed `sum`
        "\
def f(x):
    def sum(v):
        v.fill(0)
        return 0
    a = x[x > 0].sum()
    sum(x)
    b = x[x > 0].mean()
    return a + b
",
    ] {
        assert!(check(clean).is_empty(), "expected clean for:\n{clean}");
    }
}
