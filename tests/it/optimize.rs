use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn run(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["optimize/repeated-mask".to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

fn check(body: &str) -> (String, Vec<Diagnostic>) {
    let mut source = String::from("def f(x, y, z, g):\n");
    for line in body.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    let diagnostics = run(&source);
    (source, diagnostics)
}

#[track_caller]
fn assert_fix(before: &str, after: &str) {
    let (source, diagnostics) = check(before);
    assert!(!diagnostics.is_empty(), "{before}");
    assert_eq!(apply_fixes(&source, &diagnostics, false).1, 0);
    // Two masks of one statement are bound in two passes, as both edits start at one place.
    let (once, _) = apply_fixes(&source, &diagnostics, true);
    let (fixed, _) = apply_fixes(&once, &run(&once), true);
    let (expected, again) = check(after);
    assert_eq!(fixed, expected);
    assert!(again.is_empty(), "{after}");
}

#[track_caller]
fn assert_manual(body: &str) {
    let (_, diagnostics) = check(body);
    assert_eq!(diagnostics.len(), 1, "{body}");
    assert!(diagnostics[0].fix.is_none(), "{body}");
}

#[track_caller]
fn assert_clean(body: &str) {
    let (_, diagnostics) = check(body);
    assert!(diagnostics.is_empty(), "{body}");
}

#[test]
fn binds_a_repeated_mask_once() {
    assert_fix(
        "low = x[x[\"a\"] > 1][\"b\"].sum()\nhigh = x[x[\"a\"] > 1][\"c\"].mean(axis=0)",
        "mask = x[\"a\"] > 1\nlow = x[mask][\"b\"].sum()\nhigh = x[mask][\"c\"].mean(axis=0)",
    );
    // Both arguments are read before the call.
    assert_fix(
        "return g(x[(x.a > 1) & ~(x.b == -1)], x.loc[(x.a > 1) & ~(x.b == -1), \"c\"])",
        "mask = (x.a > 1) & ~(x.b == -1)\nreturn g(x[mask], x.loc[mask, \"c\"])",
    );
    // `mask` is in use, and the two masks need two names.
    assert_fix(
        "mask = y\na = x[x > 0] + y[y > 0]\nb = x[x > 0] - y[y > 0]",
        "mask = y\nmask_2 = x > 0\nmask_3 = y > 0\na = x[mask_2] + y[mask_3]\nb = x[mask_2] - y[mask_3]",
    );
    // Each branch is a block of its own.
    assert_fix(
        "if z:\n    a = y[x == 1]\n    return a - z[x == 1]\nreturn z[x == 1]",
        "if z:\n    mask = x == 1\n    a = y[mask]\n    return a - z[mask]\nreturn z[x == 1]",
    );
    // A new binding of `x` splits the masks in two groups.
    assert_fix(
        "a = x[x > 0] / x[x > 0]\nx = y\nb = x[x > 0] / x[x > 0]",
        "mask = x > 0\na = x[mask] / x[mask]\nx = y\nmask_2 = x > 0\nb = x[mask_2] / x[mask_2]",
    );
}

#[test]
fn local_tuple_lookups_do_not_count_as_masks() {
    for body in [
        "labels = ('no', 'yes')\nreturn labels[x > 1] + labels[x > 1]",
        "labels: tuple[str, str] = ('no', 'yes')\nreturn labels[x > 1], labels[x > 1]",
        "if g:\n    labels = (1, 2)\nelse:\n    labels = (3, 4)\nreturn labels[x > 1], labels[x > 1]",
        "labels = (y, z)\nreturn labels[x > 1], y[x > 1]",
        // A reduction on a single tuple element is still a call barrier.
        "labels = (y, z)\na = y[x > 1]\nlabels[x > 1].sum()\nreturn z[x > 1]",
    ] {
        assert_clean(body);
    }
    let source = "from compat import *
import numpy as np
labels = np.array([0, 1])

def label(count):
    labels = ('no', 'yes')
    return labels[count > 1] + labels[count > 1]
";
    assert!(run(source).is_empty());
}

#[test]
fn binds_only_the_surviving_row_selections() {
    let source = "def select(source, sink, period, when):
    return source[period == when], sink[period == when]
";
    let fixed = "def select(source, sink, period, when):
    mask = period == when
    return source[mask], sink[mask]
";
    let diagnostics = run(source);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(&source[diagnostics[0].range], "period == when");
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    assert_eq!(apply_fixes(source, &diagnostics, true).0, fixed);

    let before = "labels = (y, z)\nreturn labels[x > 1], y[x > 1], z[x > 1]";
    let (source, diagnostics) = check(before);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(&source[diagnostics[0].range], "x > 1");
    assert!(source[..usize::from(diagnostics[0].range.start())].ends_with("y["));
    assert_fix(
        before,
        "labels = (y, z)\nmask = x > 1\nreturn labels[x > 1], y[mask], z[mask]",
    );
    assert_fix(
        "labels = (y, z)\nreturn labels[0][x > 1].sum(), labels[1][x > 1].mean()",
        "labels = (y, z)\nmask = x > 1\nreturn labels[0][mask].sum(), labels[1][mask].mean()",
    );
    // The skipped scalar key can itself contain a row selection.
    assert_fix(
        "labels = (y, z)\nreturn labels[y[x > 1] > 0], z[x > 1]",
        "labels = (y, z)\nmask = x > 1\nreturn labels[y[mask] > 0], z[mask]",
    );
}

#[test]
fn requires_tuple_displays_bound_only_in_this_function() {
    for body in [
        "labels = (1, 2)\nif g:\n    labels = y\nreturn labels[x > 1] + labels[x > 1]",
        "labels = (1, 2)\ndef inner(labels):\n    return labels[x > 1], labels[x > 1]",
        "labels = (1, 2)\ndef inner():\n    return labels[x > 1], labels[x > 1]",
        "global labels\nlabels = (1, 2)\nreturn labels[x > 1], labels[x > 1]",
        "labels = (1, 2)\ndef change():\n    nonlocal labels\n    labels = y\nreturn labels[x > 1], labels[x > 1]",
        "labels, other = (y, z)\nreturn labels[x > 1], labels[x > 1]",
        "pair = (1, 2)\nlabels = pair\nreturn labels[x > 1], labels[x > 1]",
        "labels = tuple(y)\nreturn labels[x > 1], labels[x > 1]",
        "class C:\n    labels = (1, 2)\nreturn C.labels[x > 1], C.labels[x > 1]",
        "return labels[x > 1], labels[x > 1]",
    ] {
        let (source, diagnostics) = check(body);
        assert_eq!(diagnostics.len(), 1, "{source}");
        assert_eq!(&source[diagnostics[0].range], "x > 1");
    }
}

#[test]
fn withholds_a_fix_that_could_move_or_observe_the_mask() {
    for body in [
        // `g()` runs before the mask.
        "return g(g(), x[x > 0], y[x > 0])",
        "return f\"{z}\", x[x > 0], y[x > 0]",
        "a = 1; b = x[x > 0] + y[x > 0]",
        "a = 1; \\\n    b = x[x > 0] + y[x > 0]",
        "if z: return x[x > 0] + y[x > 0]",
        "b = x[x\n  > 0] + y[x > 0]",
        "a = x[x > 0] + y[x > 0]\nreturn locals()",
        // The first exception of the block could change.
        "try:\n    return x[\"a\"], y[x > 0], z[x > 0]\nexcept KeyError:\n    pass",
        "with z:\n    if g:\n        return x[\"a\"], y[x > 0], z[x > 0]",
        "ｍask = 1\na = x[x > 0] + y[x > 0]",
    ] {
        assert_manual(body);
    }
}

#[test]
fn forgets_masks_at_anything_that_could_write() {
    for between in [
        "g()",
        "g(x)",
        "x.sort()",
        "x.sum(out=y)",
        "n = z.sum()",
        "n = x[y > 0].fill(0)",
        "(a, b)[n > 1].sum()",
        "[a, b][0].values[n > 1].mean()",
        "'ab'[n > 1].sum()",
        "g()[n > 1].sum()",
        "y[n > 1].sum(out=z)",
        "x[0] = 1",
        "x.a = 1",
        "v = x\nv[0] = 1",
        "x = y",
        "x: int = y",
        "x += 1",
        "v = x\nv += 1",
        "v, w = z",
        "del v",
        "import v",
        "assert z",
        "global v",
        "n = (x := y)",
        "n = z and x.sort()",
        "n = 1 in x",
        "n = [x.sort() for _ in z]",
        "n = f\"{x}\"",
        "n = {**x}",
        "n = [*x]",
        "yield",
        "await z",
        "if z:\n    pass",
        "for v in z:\n    pass",
        "while z:\n    pass",
        "with z:\n    pass",
        "try:\n    pass\nfinally:\n    pass",
        "match z:\n    case _:\n        pass",
        "def h():\n    pass",
        "class H:\n    pass",
    ] {
        assert_clean(&format!("a = x[x > 0]\n{between}\nb = x[x > 0]"));
    }
}

#[test]
fn leaves_other_expressions_alone() {
    for body in [
        // One arm runs, or the second operand may not.
        "return x[x > 0] if z else y[x > 0]",
        "return z and x[x > 0] and y[x > 0]",
        "return 0 < x[x > 0] < y[x > 0]",
        "if z:\n    a = x[x > 0]\nelse:\n    a = y[x > 0]",
        // Not a mask: integers, scalars and calls.
        "return x[y & z] + x[y & z]",
        "return x[~y] + x[~y]",
        "return x[y] + x[y]",
        "return (x > 0) + (x > 0)",
        "return (\"no\", \"yes\")[x > 1] + (\"no\", \"yes\")[x > 1]",
        "return x[y in z] + x[y in z]",
        "return \"+-\"[x > 1] + \"+-\"[x > 1]",
        "return {True: 1}[x > 1] + x[x > 1]",
        "return f\"{x}\"[x > 1] + x[x > 1]",
        "return g(a=x[x > 0], **z, b=y[x > 0])",
        "return x[(x > 0) | y] + x[(x > 0) | y]",
        "return x[(x > 0) & (1 in y)] + x[(x > 0) & (1 in y)]",
        "return x[g(x) > 0] + x[g(x) > 0]",
        "return x[(y := z) > 0] + x[(y := z) > 0]",
        "return x[x > 0] + x[x > 1]",
        "return x[x > 1] + x[x > 1.0]",
    ] {
        assert_clean(body);
    }
}
