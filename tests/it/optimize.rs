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

fn run_repeated_list_element(source: &str) -> Vec<Diagnostic> {
    let rules =
        RuleSet::from_selectors(&["optimize/repeated-list-element".to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

#[track_caller]
fn assert_repeat_fix(before: &str, after: &str, expected_span: &str, expected_msg: &str) {
    let diagnostics = run_repeated_list_element(before);
    assert_eq!(diagnostics.len(), 1, "{before}\n{diagnostics:?}");
    let diag = &diagnostics[0];
    assert_eq!(&before[diag.range], expected_span, "{before}");
    assert_eq!(diag.message, expected_msg, "{before}");
    let (fixed, applied) = apply_fixes(before, &diagnostics, false);
    assert_eq!(applied, 1, "expected safe fix for:\n{before}");
    assert_eq!(fixed, after, "{before}");
    // Verify idempotence: re-running after autofix yields zero diagnostics.
    let rerun = run_repeated_list_element(&fixed);
    assert!(rerun.is_empty(), "not idempotent:\n{fixed}\n{rerun:?}");
}

#[track_caller]
fn assert_repeat_clean(source: &str) {
    let diagnostics = run_repeated_list_element(source);
    assert!(
        diagnostics.is_empty(),
        "expected clean:\n{source}\ngot: {diagnostics:?}"
    );
}

#[test]
fn repeated_list_element_positive_and_autofix() {
    assert_repeat_fix(
        "def copies(value):\n    return [value for _ in range(10)]\n",
        "def copies(value):\n    return [value] * 10\n",
        "[value for _ in range(10)]",
        "This comprehension repeats the same reference. Use `[value] * 10`.",
    );
    assert_repeat_fix(
        "def slots(rows):\n    return [None for _ in range(len(rows))]\n",
        "def slots(rows):\n    return [None] * len(rows)\n",
        "[None for _ in range(len(rows))]",
        "Use `[None] * len(rows)` to make one placeholder per row.",
    );
    assert_repeat_fix(
        "def setup(sink, make):\n    waiting = make()\n    sink.side_effect = [waiting for _ in range(10)]\n",
        "def setup(sink, make):\n    waiting = make()\n    sink.side_effect = [waiting] * 10\n",
        "[waiting for _ in range(10)]",
        "This comprehension repeats the same reference. Use `[waiting] * 10`.",
    );
    // Annotated assignment (both name and attribute targets) and literal spelling preservation.
    assert_repeat_fix(
        "def alloc(rows):\n    out: list[None] = [None for _ in range(1_000)]\n    return out\n",
        "def alloc(rows):\n    out: list[None] = [None] * 1_000\n    return out\n",
        "[None for _ in range(1_000)]",
        "This comprehension repeats the same reference. Use `[None] * 1_000`.",
    );
    assert_repeat_fix(
        "def fill(sink):\n    waiting: object = object()\n    sink.items: list[object] = [waiting for _ in range(0x10)]\n",
        "def fill(sink):\n    waiting: object = object()\n    sink.items: list[object] = [waiting] * 0x10\n",
        "[waiting for _ in range(0x10)]",
        "This comprehension repeats the same reference. Use `[waiting] * 0x10`.",
    );
    // Boundary counts: 2 and i32::MAX.
    assert_repeat_fix(
        "def min_count(item):\n    return [item for _ in range(2)]\n",
        "def min_count(item):\n    return [item] * 2\n",
        "[item for _ in range(2)]",
        "This comprehension repeats the same reference. Use `[item] * 2`.",
    );
    assert_repeat_fix(
        "def max_count(item):\n    return [item for _ in range(2147483647)]\n",
        "def max_count(item):\n    return [item] * 2147483647\n",
        "[item for _ in range(2147483647)]",
        "This comprehension repeats the same reference. Use `[item] * 2147483647`.",
    );
    // Token adjacency, outer parentheses, outer comments, Unicode names, and proxy references.
    assert_repeat_fix(
        "def tight(value):\n    return[value for _ in range(10)]\n",
        "def tight(value):\n    return [value] * 10\n",
        "[value for _ in range(10)]",
        "This comprehension repeats the same reference. Use `[value] * 10`.",
    );
    assert_repeat_fix(
        "def parens(value):\n    return ([value for _ in range(10)])  # keep comment\n",
        "def parens(value):\n    return ([value] * 10)  # keep comment\n",
        "[value for _ in range(10)]",
        "This comprehension repeats the same reference. Use `[value] * 10`.",
    );
    assert_repeat_fix(
        "def unicode_var(résultat):\n    return [résultat for _ in range(4)]\n",
        "def unicode_var(résultat):\n    return [résultat] * 4\n",
        "[résultat for _ in range(4)]",
        "This comprehension repeats the same reference. Use `[résultat] * 4`.",
    );
    // A proxy held as a plain stable local reference is a positive (no attribute read).
    assert_repeat_fix(
        "class Proxy:\n    def __getattr__(self, name):\n        raise AssertionError(name)\n\ndef hold():\n    proxy = Proxy()\n    return [proxy for _ in range(3)]\n",
        "class Proxy:\n    def __getattr__(self, name):\n        raise AssertionError(name)\n\ndef hold():\n    proxy = Proxy()\n    return [proxy] * 3\n",
        "[proxy for _ in range(3)]",
        "This comprehension repeats the same reference. Use `[proxy] * 3`.",
    );
    // Ordinary method positives (including single-underscore private names) and class attribute `range`.
    assert_repeat_fix(
        "class C:\n    def f(self, value):\n        return [value for _ in range(3)]\n",
        "class C:\n    def f(self, value):\n        return [value] * 3\n",
        "[value for _ in range(3)]",
        "This comprehension repeats the same reference. Use `[value] * 3`.",
    );
    assert_repeat_fix(
        "class C:\n    def f(self, _value):\n        return [_value for _ in range(3)]\n",
        "class C:\n    def f(self, _value):\n        return [_value] * 3\n",
        "[_value for _ in range(3)]",
        "This comprehension repeats the same reference. Use `[_value] * 3`.",
    );
    assert_repeat_fix(
        "class Holder:\n    range = object\n    def method(self, value):\n        return [value for _ in range(3)]\n",
        "class Holder:\n    range = object\n    def method(self, value):\n        return [value] * 3\n",
        "[value for _ in range(3)]",
        "This comprehension repeats the same reference. Use `[value] * 3`.",
    );
}

#[test]
fn repeated_list_element_rejects_counts_iterables_and_elements() {
    let body = r#"
class Count(int):
    def __rmul__(self, other):
        return "custom"

class Sensitive:
    @property
    def value(self):
        return 1

class Proxy:
    def __getattr__(self, name):
        return 1

def negative_counts(n: int, args, rows, value):
    c = Count(2)
    a = [None for _ in range(n)]
    b = [None for _ in range(c)]
    d = [None for _ in range(np.array(2))]
    e = [None for _ in range(0)]
    f = [None for _ in range(1)]
    g = [None for _ in range(-5)]
    h = [None for _ in range(2147483648)]
    i = [None for _ in range(10**100)]
    j = [None for _ in range(2 + 3)]
    k = [None for _ in range(*args)]
    l = [None for _ in range(0, 10)]
    m = [None for _ in range(stop=10)]
    p = [value for _ in range(len(rows))]
    q = [None for _ in range(len(rows, rows))]
    r = [None for _ in range(len(*rows))]
    s = [None for _ in range(len(rows.items))]
    t = [None for _ in range(len(unbound_rows))]
    u = [None for _ in range(len(a), len(b))]
    return a, b, d, e, f, g, h, i, j, k, l, m, p, q, r, s, t, u

def negative_iterables(mask_a, mask_b, custom_iter):
    a = [None for _ in {1, 2, 3}]
    b = [None for _ in frozenset([1, 2, 3])]
    c = [None for _ in (mask_a & mask_b)]
    d = [None for _ in custom_iter()]
    e = [None for _ in np.arange(10)]
    f = [None for _ in itertools.repeat(None, 10)]
    g = [None for _ in pd.Index([1, 2, 3])]
    return a, b, c, d, e, f, g

def negative_elements(obj, xs, i, value):
    a = [[] for _ in range(10)]
    b = [{} for _ in range(10)]
    c = [{1} for _ in range(10)]
    d = [obj() for _ in range(10)]
    e = [obj.value for _ in range(10)]
    f = [Sensitive().value for _ in range(10)]
    g = [Proxy().attr for _ in range(10)]
    h = [xs[i] for _ in range(10)]
    j = [value for value in range(10)]
    k = [0 for _ in range(10)]
    l = [value for _ in range(10) if value]
    m = [value for _ in range(10) for _ in range(2)]
    p = [None for (x,) in range(10)]
    return a, b, c, d, e, f, g, h, j, k, l, m, p

async def negative_async(value):
    return [value async for _ in range(10)]

def negative_contexts(value):
    a = ([value for _ in range(10)],)
    b = f"{[value for _ in range(10)]}"
    c = (value for _ in range(10))
    d = {value for _ in range(10)}
    e = lambda v: [v for _ in range(10)]
    f = [
        value for _ in range(10)
    ]
    g = h = [value for _ in range(10)]
    x, y = [value for _ in range(2)]
    a[0] = [value for _ in range(10)]
    [value for _ in range(10)]
    return a, b, c, d, e, f, g, h, x, y

MODULE_LEVEL = [None for _ in range(10)]

class ClassLevel:
    v = 1
    items = [v for _ in range(10)]
"#;
    assert_repeat_clean(body);
    let with_imports = format!("import itertools\nimport numpy as np\nimport pandas as pd\n{body}");
    assert_repeat_clean(&with_imports);
}

#[test]
fn repeated_list_element_guards_bindings_and_builtins() {
    for source in [
        // Wildcard import blocks builtin trust.
        "from m import *\ndef f(rows):\n    return [None for _ in range(len(rows))]\n",
        "from m import *\ndef f(value):\n    return [value for _ in range(10)]\n",
        // Aliased builtins import rebound via global must not receive a Safe rewrite.
        "from builtins import range as r\ndef swap():\n    global r\n    r = object\ndef f(value):\n    return [value for _ in r(3)]\n",
        // Shadowed range or len (parameter, local, later module write, import, global in another fn, PEP 695).
        "def f(rows, range):\n    return [None for _ in range(len(rows))]\n",
        "def f(rows, len):\n    return [None for _ in range(len(rows))]\n",
        "def f(rows):\n    return [None for _ in range(len(rows))]\nrange = object\n",
        "def f(rows):\n    return [None for _ in range(len(rows))]\nlen = object\n",
        "from m import range\ndef f(value):\n    return [value for _ in range(10)]\n",
        "from m import len\ndef f(rows):\n    return [None for _ in range(len(rows))]\n",
        "import builtins\ndef f(value):\n    return [value for _ in builtins.range(10)]\n",
        "def change():\n    global range\n    range = object\ndef f(value):\n    return [value for _ in range(10)]\n",
        "def change():\n    global len\n    len = object\ndef f(rows):\n    return [None for _ in range(len(rows))]\n",
        "def f[range](value):\n    return [value for _ in range(10)]\n",
        "def f[len](rows):\n    return [None for _ in range(len(rows))]\n",
        // Value binding hazards: global, free, deleted, conditional, later, nonlocal, rebound, unpacking.
        "GLOBAL = object()\ndef f():\n    return [GLOBAL for _ in range(10)]\n",
        "def outer(value):\n    def inner():\n        return [value for _ in range(10)]\n    return inner()\n",
        "def f(value):\n    del value\n    return [value for _ in range(10)]\n",
        "def f(flag, make):\n    if flag:\n        value = make()\n    return [value for _ in range(10)]\n",
        "def f():\n    out = [value for _ in range(10)]\n    value = 1\n    return out\n",
        "def f(make):\n    value = make()\n    def change():\n        nonlocal value\n        value = make()\n    change()\n    return [value for _ in range(10)]\n",
        "def f(value):\n    value = 2\n    return [value for _ in range(10)]\n",
        "def f(pair):\n    value, _ = pair\n    return [value for _ in range(10)]\n",
        "def f():\n    value = [value for _ in range(10)]\n    return value\n",
        "def f():\n    rows = [None for _ in range(len(rows))]\n    return rows\n",
        "rows = [1, 2]\ndef f():\n    rows = [None for _ in range(len(rows))]\n    return rows\n",
        "def f():\n    global value\n    value = 1\n    return [value for _ in range(10)]\n",
        "def outer():\n    value = 1\n    def inner():\n        nonlocal value\n        return [value for _ in range(10)]\n    return inner()\n",
        "def f(𝐱):\n    return [𝐱 for x in range(10)]\n",
        // Class-private name mangling collisions in both directions (and nested/delete variants).
        "class C:\n    def f(self, __x):\n        return [__x for _C__x in range(3)]\n",
        "class C:\n    def f(self, _C__x):\n        return [_C__x for __x in range(3)]\n",
        "class C:\n    def f(self, __x):\n        del _C__x\n        return [__x for _ in range(3)]\n",
        "class C:\n    def f(self):\n        def inner(__x):\n            return [__x for _C__x in range(3)]\n        return inner(42)\n",
        "class C:\n    def f(self, _C__rows):\n        del __rows\n        return [None for _ in range(len(_C__rows))]\n",
    ] {
        assert_repeat_clean(source);
    }
    // Check `t"..."` template string if supported by parser (Python 3.14).
    assert_repeat_clean("def f(value):\n    return t\"{[value for _ in range(10)]}\"\n");
}

fn run_list_then_sort(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["optimize/list-then-sort".to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

#[track_caller]
fn assert_sort_hit(source: &str, expected_span: &str, expected_msg: &str) {
    let diagnostics = run_list_then_sort(source);
    assert_eq!(diagnostics.len(), 1, "{source}\n{diagnostics:?}");
    let diag = &diagnostics[0];
    assert_eq!(&source[diag.range], expected_span, "{source}");
    assert_eq!(diag.message, expected_msg, "{source}");
    assert!(diag.fix.is_none(), "expected no fix for:\n{source}");
}

#[track_caller]
fn assert_sort_clean(source: &str) {
    let diagnostics = run_list_then_sort(source);
    assert!(
        diagnostics.is_empty(),
        "expected clean:\n{source}\ngot: {diagnostics:?}"
    );
}

#[test]
fn list_then_sort_positive_messages_and_spans() {
    assert_sort_hit(
        "def ascending(source):\n    if source is None:\n        return []\n    ordered = list(source)\n    ordered.sort()\n    return ordered\n",
        "ordered.sort()",
        "Return `sorted(source)` directly instead of building, sorting and returning a temporary list.",
    );
    assert_sort_hit(
        "def descending(source):\n    ordered = list(source)\n    ordered.sort(reverse=True)\n    return ordered\n",
        "ordered.sort(reverse=True)",
        "Return `sorted(source, reverse=True)` directly instead of building, sorting and returning a temporary list.",
    );
    assert_sort_hit(
        "def explicit_false(source):\n    ordered = list(source)\n    ordered.sort(reverse=False)\n    return ordered\n",
        "ordered.sort(reverse=False)",
        "Return `sorted(source, reverse=False)` directly instead of building, sorting and returning a temporary list.",
    );
    // Arch corpus pattern with subscript expression.
    assert_sort_hit(
        "class MCS:\n    @property\n    def included(self):\n        self._has_been_computed()\n        incl_loc = self._pvalues.Pvalue >= self.size\n        included = list(self._pvalues.index[incl_loc])\n        included.sort()\n        return included\n",
        "included.sort()",
        "Return `sorted(self._pvalues.index[incl_loc])` directly instead of building, sorting and returning a temporary list.",
    );
    // Attribute iterable (even as 1-param function), custom iterable materialized by builtin list.
    assert_sort_hit(
        "def attr_source(obj):\n    out = list(obj.items)\n    out.sort()\n    return out\n",
        "out.sort()",
        "Return `sorted(obj.items)` directly instead of building, sorting and returning a temporary list.",
    );
    assert_sort_hit(
        "class CustomIter:\n    def __iter__(self):\n        return iter([3, 1, 2])\n\ndef from_custom():\n    src = CustomIter()\n    out = list(src)\n    out.sort()\n    return out\n",
        "out.sort()",
        "Return `sorted(src)` directly instead of building, sorting and returning a temporary list.",
    );
    // Methods, single-underscore locals, class attributes named `list`/`sorted`, varargs, decorators, unrelated nested locals.
    assert_sort_hit(
        "class Holder:\n    list = object\n    sorted = object\n    def m(self, source):\n        _out = list(source)\n        _out.sort()\n        return _out\n",
        "_out.sort()",
        "Return `sorted(source)` directly instead of building, sorting and returning a temporary list.",
    );
    assert_sort_hit(
        "class Seq:\n    def sorted_copy(self):\n        out = list(self)\n        out.sort()\n        return out\n",
        "out.sort()",
        "Return `sorted(self)` directly instead of building, sorting and returning a temporary list.",
    );
    assert_sort_hit(
        "def with_nested_same_name(source):\n    \"\"\"Mentions locals and eval in docstring.\"\"\"\n    def helper(out):\n        return out\n    out = list(source)\n    out.sort()\n    return out\n",
        "out.sort()",
        "Return `sorted(source)` directly instead of building, sorting and returning a temporary list.",
    );
    // Helper parameter named `eval` does not suppress a valid hit.
    assert_sort_hit(
        "def helper_eval_param(source):\n    def helper(eval):\n        return eval\n    _ = helper(42)\n    out = list(source)\n    out.sort()\n    return out\n",
        "out.sort()",
        "Return `sorted(source)` directly instead of building, sorting and returning a temporary list.",
    );
    assert_sort_hit(
        "@cache\ndef decorated(source):\n    out = list(source)\n    out.sort()\n    return out\n",
        "out.sort()",
        "Return `sorted(source)` directly instead of building, sorting and returning a temporary list.",
    );
    // Recommendations themselves are clean under both `optimize/list-then-sort` and `python/pass-through-function`.
    let both = RuleSet::from_selectors(
        &[
            "optimize/list-then-sort".to_string(),
            "python/pass-through-function".to_string(),
        ],
        &[],
    )
    .unwrap();
    let recommendations = "def ascending(source):\n    if source is None:\n        return []\n    return sorted(source)\n\ndef descending(source):\n    return sorted(source, reverse=True)\n\ndef explicit_false(source):\n    return sorted(source, reverse=False)\n\ndef attr_source(obj):\n    return sorted(obj.items)\n\n@cache\ndef decorated(source):\n    return sorted(source)\n\nclass Seq:\n    def sorted_copy(self):\n        return sorted(self)\n";
    let res = xpx::check_source(recommendations, Path::new("example.py"), &both);
    assert!(res.syntax_error.is_none());
    assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
    // Bare wrappers that would trigger `python/pass-through-function` after rewriting are skipped.
    for (before, rewritten) in [
        (
            "def varargs(*source):\n    out = list(source)\n    out.sort()\n    return out\n",
            "def varargs(*source):\n    return sorted(source)\n",
        ),
        (
            "def extra_default(source, extra=False):\n    out = list(source)\n    out.sort()\n    return out\n",
            "def extra_default(source, extra=False):\n    return sorted(source)\n",
        ),
        (
            "def extra_unused(source, extra):\n    out = list(source)\n    out.sort()\n    return out\n",
            "def extra_unused(source, extra):\n    return sorted(source)\n",
        ),
        (
            "@deprecated\ndef dep(source):\n    out = list(source)\n    out.sort()\n    return out\n",
            "@deprecated\ndef dep(source):\n    return sorted(source)\n",
        ),
    ] {
        assert_sort_clean(before);
        let after_res = xpx::check_source(rewritten, Path::new("example.py"), &both);
        assert!(
            after_res
                .diagnostics
                .iter()
                .any(|d| d.rule.id == "python/pass-through-function"),
            "expected pass-through-function on:\n{rewritten}"
        );
    }
}

#[test]
fn list_then_sort_zero_hit_controls_with_and_without_imports() {
    let body = r#"
class Reverse(list):
    def sort(self):
        self.reverse()

class Proxy:
    def __getattr__(self, name):
        return lambda *a, **kw: None

def unrelated_types(mask, bits, xs):
    a, b = {1, 2}, frozenset({1, 3})
    d = {"k": 1}
    arr = np.array([3, 1, 2])
    arr.sort()
    p = Proxy()
    p.sort()
    return a & b, mask & bits, d, arr, p

def custom_sort(xs):
    out = Reverse(xs)
    out.sort()
    return out

def passthrough(source):
    out = list(source)
    out.sort()
    return out

def passthrough_doc(source):
    """Sort copy."""
    out = list(source)
    out.sort()
    return out

def passthrough_default(source=()):
    out = list(source)
    out.sort()
    return out

def annotated_assign(source):
    out: list[int] = list(source)
    out.sort()
    return out

def annotation_then_assign(source):
    out: list[int]
    out = list(source)
    out.sort()
    return out

def chained_alias(source):
    alias = out = list(source)
    out.sort()
    return out

def alias_between(source):
    out = list(source)
    alias = out
    out.sort()
    return out

def alias_after(source):
    out = list(source)
    out.sort()
    alias = out
    return out

def use_between(source, log):
    out = list(source)
    log(out)
    out.sort()
    return out

def in_try_except(source):
    try:
        out = list(source)
        out.sort()
        return out
    except TypeError:
        return out

def in_try_finally(source):
    try:
        out = list(source)
        out.sort()
        return out
    finally:
        pass

def in_with(source, cm):
    with cm:
        out = list(source)
        out.sort()
        return out

def in_if_branch(source, flag):
    if flag:
        out = list(source)
        out.sort()
        return out
    return []

def dead_code_after_return(source):
    if source is None:
        return []
    out = list(source)
    out.sort()
    return out
    return []
"#;
    assert_sort_clean(body);
    let with_imports = format!("import itertools\nimport numpy as np\nimport pandas as pd\n{body}");
    assert_sort_clean(&with_imports);
}

#[test]
fn list_then_sort_rejects_call_shapes() {
    let body = r"
def with_key(source):
    out = list(source)
    out.sort(key=len)
    return out

def key_reads_local(source):
    out = list(source)
    out.sort(key=lambda i: len(out) or i)
    return out

def dynamic_flag(source, flag):
    out = list(source)
    out.sort(reverse=flag)
    return out

def int_flag(source):
    out = list(source)
    out.sort(reverse=1)
    return out

def sort_variadic(source, args, kwargs):
    out = list(source)
    out.sort(*args, **kwargs)
    return out

def sort_assigned(source):
    if source is None:
        return []
    out = list(source)
    res = out.sort()
    return out

def list_variadic(source, kwargs):
    if source is None:
        return []
    out = list(*source)
    out.sort()
    return out

def list_kw(source, kwargs):
    if source is None:
        return []
    out = list(source, **kwargs)
    out.sort()
    return out

def list_call_arg(d):
    if d is None:
        return []
    out = list(d.keys())
    out.sort()
    return out

def list_multiline_arg(a, b):
    if a is None:
        return []
    out = list(a[
        b
    ])
    out.sort()
    return out

def list_walrus_arg(a, b):
    if a is None:
        return []
    out = list(a[(k := b)])
    out.sort()
    return out

def returns_other(source):
    if source is None:
        return []
    out = list(source)
    out.sort()
    return source
";
    assert_sort_clean(body);
    let with_imports = format!("import itertools\nimport numpy as np\nimport pandas as pd\n{body}");
    assert_sort_clean(&with_imports);
}

#[test]
fn list_then_sort_rejects_captures_and_scopes() {
    let body = r"
def comparator_closure():
    class Read:
        def __lt__(self, other):
            return len(out) > 0
    items = [Read(), Read()]
    out = list(items)
    out.sort()
    return out

def closure_capture(source):
    def peek():
        return out
    out = list(source)
    out.sort()
    return out

def lambda_capture(source):
    peek = lambda: out
    out = list(source)
    out.sort()
    return out

def earlier_param(out):
    if out is None:
        return []
    out = list(out)
    out.sort()
    return out

def earlier_binding(source):
    out = []
    out = list(source)
    out.sort()
    return out

def earlier_reference_unbound(source):
    if False:
        print(out)
    out = list(source)
    out.sort()
    return out

def self_reference():
    out = list(out)
    out.sort()
    return out

def global_output(source):
    global out
    out = list(source)
    out.sort()
    return out

def nonlocal_output(source):
    out = []
    def inner():
        nonlocal out
        out = list(source)
        out.sort()
        return out
    return inner()

def nonlocal_rebound(source):
    def mutate():
        nonlocal out
        out = []
    out = list(source)
    out.sort()
    return out

class MangledCapture:
    def a(self, xs):
        def peek():
            return _MangledCapture__out
        __out = list(xs)
        __out.sort()
        return __out

    def b(self, xs):
        def peek():
            return __out
        _MangledCapture__out = list(xs)
        _MangledCapture__out.sort()
        return _MangledCapture__out

MOD_LIST = list([3, 1, 2])
MOD_LIST.sort()

class ClassScope:
    cls_list = list([3, 1, 2])
    cls_list.sort()
";
    assert_sort_clean(body);
    let with_imports = format!("import itertools\nimport numpy as np\nimport pandas as pd\n{body}");
    assert_sort_clean(&with_imports);
}

#[test]
fn list_then_sort_guards_builtins_and_frame_inspection() {
    for source in [
        // Star imports block builtin trust.
        "from m import *\ndef f(source):\n    if source is None:\n        return []\n    out = list(source)\n    out.sort()\n    return out\n",
        // Shadowed/re-exported list or sorted.
        "from m import list\ndef f(source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "from m import sorted\ndef f(source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "import builtins\ndef f(source):\n    out = builtins.list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f(source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\nlist = object\n",
        "def f(source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\nsorted = object\n",
        "def f(source, list):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f(source, sorted):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f(flag, source):\n    if flag:\n        sorted = object\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def outer():\n    sorted = object\n    def inner(source):\n        out = list(source)\n        out.sort(reverse=True)\n        return out\n    return inner\n",
        "def patch():\n    global sorted\n    sorted = object\ndef f(source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def patch():\n    global list\n    list = object\ndef f(source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f[list](source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f[sorted](source):\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "class C[sorted]:\n    def m(self, source):\n        out = list(source)\n        out.sort(reverse=True)\n        return out\n",
        // Global `out` + earlier reference before local assignment.
        "out = [1]\ndef f(source):\n    if False:\n        print(out)\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        // Frame inspection variants.
        "def f(source):\n    _ = locals()\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f(source):\n    _ = vars()\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f(source):\n    _ = eval('1')\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "def f(source):\n    exec('pass')\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "import inspect\ndef f(source):\n    _ = inspect.currentframe()\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "import sys\ndef f(source):\n    _ = sys._getframe()\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "from sys import _getframe as gf\ndef f(source):\n    _ = gf()\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        "from inspect import currentframe as cf\ndef f(source):\n    _ = cf()\n    out = list(source)\n    out.sort(reverse=True)\n    return out\n",
        // Direct `f_locals` access via aliased frame getter or `inspect.stack()`.
        "import inspect\nframe = inspect.currentframe\ndef f():\n    seen = frame().f_locals\n    class Item(int):\n        def __lt__(self, other):\n            return super().__lt__(other) if 'out' in seen else super().__gt__(other)\n    values = [Item(2), Item(1)]\n    out = list(values)\n    out.sort()\n    return out\n",
        "import inspect\ndef f():\n    seen = inspect.stack()[0].frame.f_locals\n    values = [2, 1]\n    out = list(values)\n    out.sort()\n    return out\n",
    ] {
        assert_sort_clean(source);
    }
}
