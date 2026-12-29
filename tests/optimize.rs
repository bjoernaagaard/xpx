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
    apply_unsafe_diags(source, &diags)
}

fn apply_unsafe_diags(source: &str, diags: &[Diagnostic]) -> String {
    assert_eq!(apply_fixes(source, diags, false).1, 0, "must be unsafe fix");
    let (fixed, applied) = apply_fixes(source, diags, true);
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

    let after = apply_unsafe_diags(before, &diags);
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
    let diags = check(bitwise);
    assert_eq!(diags.len(), 1);
    let fixed_bitwise = apply_unsafe_diags(bitwise, &diags);
    assert!(fixed_bitwise.contains("mask = (frame[\"a\"] > 1) & (frame[\"b\"] < 5)"));

    for src in [
        "\
def f(frame):
    a = frame.loc[frame[\"a\"] > 1, \"x\"].sum()
    b = frame.loc[frame[\"a\"] > 1, \"y\"].sum()
    return a + b
",
        "\
def f(frame):
    count = (frame[\"a\"] > 1).sum()
    share = (frame[\"a\"] > 1).mean()
    return count, share
",
        "\
def f(df, lo, hi):
    a = df[df[\"x\"].between(lo, hi)][\"a\"].sum()
    b = df[df[\"x\"].between(lo, hi)][\"b\"].sum()
    return a + b
",
        "\
def f(df, pat):
    a = df[df[\"s\"].str.contains(pat)][\"a\"].sum()
    b = df[df[\"s\"].str.contains(pat)][\"b\"].sum()
    return a + b
",
    ] {
        let diags = check(src);
        assert_eq!(diags.len(), 1, "expected hit for:\n{src}");
        let _ = apply_unsafe_diags(src, &diags);
    }

    // Chained receivers (`abs().between`, `.str.lower().str.contains`), `quantile(lo)` on a
    // subscript, and unrelated pure generators in the same function still trigger.
    for src in [
        "\
def f(df, lo, hi):
    a = df[df[\"x\"].abs().between(lo, hi)][\"a\"].sum()
    b = df[df[\"x\"].abs().between(lo, hi)][\"b\"].sum()
    return a + b
",
        "\
def f(df, pat):
    a = df[df[\"s\"].str.lower().str.contains(pat)][\"a\"].sum()
    b = df[df[\"s\"].str.lower().str.contains(pat)][\"b\"].sum()
    return a + b
",
        "\
def f(df, lo):
    a = df[df[\"x\"] > df[\"x\"].quantile(lo)][\"a\"].sum()
    b = df[df[\"x\"] > df[\"x\"].quantile(lo)][\"b\"].sum()
    return a + b
",
        "\
def f(df, xs):
    total = sum(v for v in xs)
    a = df[df[\"a\"] > 1][\"x\"].sum()
    b = df[df[\"a\"] > 1][\"y\"].sum()
    return total + a + b
",
        "\
def f(df):
    allowed = [1, 2]
    a = df[df[\"x\"].isin(allowed)][\"a\"].sum()
    b = df[df[\"x\"].isin(allowed)][\"b\"].sum()
    return a + b
",
        "\
import pandas as pd

def f(df, other: pd.DataFrame):
    a = df[df[\"a\"].isin(other[\"id\"])][\"x\"].sum()
    b = df[df[\"a\"].isin(other[\"id\"])][\"y\"].sum()
    return a + b
",
        "\
def f(df, ids: list[int]):
    a = df[df[\"a\"].isin(ids)][\"x\"].sum()
    b = df[df[\"a\"].isin(ids)][\"y\"].sum()
    return a + b
",
        "\
import numpy as np

def f(x, fmt, xs):
    a = x[x > 0].sum()
    _ = np.asarray(x * 2)
    pass
    b = x[x > 0].mean()
    return a, b, \" \".join(map(fmt, xs))
",
    ] {
        let diags = check(src);
        assert_eq!(diags.len(), 1, "expected hit for:\n{src}");
        let _ = apply_unsafe_diags(src, &diags);
    }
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
    assert_eq!(
        fixed_ml,
        "\
def f(frame):
    mask = ((frame[\"a\"] > 1)
        & (frame[\"b\"] < 5))
    low = frame[
        mask
    ][\"x\"].sum()
    high = frame[
        mask
    ][\"y\"].sum()
    return low + high
"
    );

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
}

#[test]
fn repeated_mask_council_mutation_barrier_regressions() {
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
        // In-place AugAssign on aliased view or stored container element
        "\
def f(arr):
    view = arr[:]
    a = arr[arr > 0].sum()
    view += 1
    b = arr[arr > 0].mean()
    return a + b
",
        "\
def f(arr):
    cols = {}
    cols[\"a\"] = arr
    a = arr[arr > 1].sum()
    cols[\"a\"] += 10
    b = arr[arr > 1].sum()
    return a + b
",
        // Positional `out` ufunc/reduction and inplace `where`
        "\
import numpy as np

def f(x, y):
    a = x[x > 0].sum()
    np.sqrt(y, x)
    b = x[x > 0].mean()
    return a + b
",
        "\
def f(x, y):
    a = x[x > 0].sum()
    y.max(0, x)
    b = x[x > 0].sum()
    return a + b
",
        "\
def f(x):
    a = x[x > 0].sum()
    x.where(x > 0, 5, inplace=True)
    b = x[x > 0].mean()
    return a + b
",
        // LHS subscript receiver mutation before index
        "\
def f(x, mutate):
    a = x[x > 0].sum()
    mutate(x)[x > 0] = 3
    return a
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

    // Positive: DataFrame/array loaded from calls (`pd.read_csv`, `np.arange`) are not blocked
    // by the wrapper-receiver guard when the mask's own operand is used.
    for loaded in [
        "import pandas as pd\ndef f(path):\n    df = pd.read_csv(path)\n    lo = df.loc[df[\"a\"] > 1, \"b\"].mean()\n    hi = df.loc[df[\"a\"] > 1, \"c\"].mean()\n    return lo, hi\n",
        "import numpy as np\ndef f(n):\n    x = np.arange(n)\n    return x[x > 0].sum() + x[x > 0].mean()\n",
        "import numpy as np\ndef f(n):\n    x = np.arange(n)\n    y = np.sin(x)\n    a = y[x > 3].sum()\n    k = y.max()\n    return a + y[x > 3].mean() + k\n",
    ] {
        let diags = check(loaded);
        assert_eq!(diags.len(), 1, "{loaded}");
        assert!(diags[0].fix.is_some(), "{loaded}");
    }

    // Reserve enclosing module bindings so hoisting does not shadow `@mask` in `.query(...)`.
    let global_mask = "\
mask = 3
def f(df):
    a = (df[\"x\"] > 0).sum()
    b = (df[\"x\"] > 0).mean()
    return a, b, df.query(\"x > @mask\")
";
    let fixed_global = apply_unsafe(global_mask);
    assert!(
        fixed_global.contains("mask_2 = df[\"x\"] > 0"),
        "{fixed_global}"
    );
}

#[test]
fn repeated_mask_escaping_views_callbacks_and_nested_lambdas() {
    // View-returning methods (`astype(copy=False)`, `to_numpy()`), tuple/list/return escaping
    // masks, debug f-strings, and same-statement name rebinding before mask withhold hoisting.
    for no_hoist in [
        "def f(x):\n    a = (x > 0).astype(bool, copy=False)\n    b = (x > 0).astype(bool, copy=False)\n    return a, b\n",
        "def f(s):\n    a = (s > 0).to_numpy()\n    b = (s > 0).to_numpy()\n    return a, b\n",
        "def f(x):\n    a, b = x.isna(), x.isna()\n    return a, b\n",
        "def f(x):\n    return [x.isna(), x.isna()]\n",
        "def f(x):\n    a = ((x > 0) & (x < 3)).sum()\n    return(x > 0) & (x < 3)\n",
        "def f(x):\n    a = (x > 0).sum()\n    return f\"{(x > 0).sum()=}\", a\n",
        "def f(x, new_x):\n    d = {}\n    x, d[(x > 0).sum()] = (new_x, 1)\n    return d[(x > 0).sum()]\n",
        "def f(df, allowed):\n    return len(df[df[\"x\"].isin(allowed)]), len(df[df[\"x\"].isin(allowed)])\n",
        "def f(df, it):\n    return df[\"x\"].isin(values=it).sum(), df[\"x\"].isin(values=it).sum()\n",
        "def f(df, p, q):\n    a = df[df[\"x\"].isin(p) & df[\"y\"].isin(q)][\"a\"].sum()\n    b = df[df[\"x\"].isin(p) & df[\"y\"].isin(q)][\"b\"].sum()\n    return a + b\n",
        "def f(s):\n    data = {\"ids\": iter([1])}\n    return s.isin(data[\"ids\"]).sum(), s.isin(data[\"ids\"]).sum()\n",
        "def f(df, ids):\n    return df.isin({\"a\": ids}).sum(), df.isin({\"a\": ids}).sum()\n",
        "def f(x):\n    a = (x > 0).sum()\n    return t\"{(x > 0).sum()}\", a\n",
        "def f(x, flag):\n    if flag:\n        a = 1; \\\n    b = (x > 0).sum(); c = (x > 0).mean()\n    return 0\n",
        "def f(x):\n    assert (x > 0).sum() == (x > 0).sum()\n",
    ] {
        let diags = check(no_hoist);
        assert_eq!(diags.len(), 1, "{no_hoist}");
        assert!(diags[0].fix.is_none(), "expected no fix for:\n{no_hoist}");
    }

    // Token-adjacent replacement preserves whitespace separation so `return(x).isna().mean()`
    // never fuses into `returnmask.mean()`.
    let tight_return = "def f(x):\n    a = x.isna().sum()\n    return(x).isna().mean()\n";
    let fixed_tight = apply_unsafe(tight_return);
    assert!(fixed_tight.contains("return mask.mean()"), "{fixed_tight}");

    // Eager callbacks, overwrite_input, shadowed container constructors, callable indexers,
    // module helpers, queue `.get()`, and comprehension/annotation writes act as barriers.
    for clean in [
        "def f(x):\n    a = (x > 0).sum()\n    sorted([1], key=lambda _: x.fill(0))\n    return a, (x > 0).sum()\n",
        "def f(x, reset):\n    a = (x > 0).sum()\n    x.assign(y=reset)\n    return a, (x > 0).sum()\n",
        "def f(x, key_fn):\n    a = (x > 0).sum()\n    x.sort_values(key=key_fn)\n    return a, (x > 0).sum()\n",
        "import numpy as np\ndef f(x, pair):\n    a = x[x > 0].sum()\n    np.isnan(*pair)\n    return a + x[x > 0].sum()\n",
        "import numpy as np\ndef f(x):\n    a = x[x > 0].sum()\n    np.median(x, overwrite_input=True)\n    return a + x[x > 0].sum()\n",
        "def f(x, df):\n    a = x[x > 0].sum()\n    df.groupby(lambda _: x.fill(0) or 1).sum()\n    return a + x[x > 0].sum()\n",
        "def f(x, df):\n    a = x[x > 0].sum()\n    _ = df.loc[lambda d: x.fill(0) or [0]]\n    return a + x[x > 0].sum()\n",
        "def f(x):\n    def dict():\n        return x\n    d = dict()\n    a = x[x > 0].sum()\n    d[\"a\"] = -1\n    return a + x[x > 0].mean()\n",
        "import cleaning\ndef f(x):\n    a = x[x > 0].sum()\n    cleaning.fillna(x)\n    return a + x[x > 0].sum()\n",
        "def f(x):\n    a = x[x > 0].sum()\n    x.fill(0).abc: int\n    return a + x[x > 0].sum()\n",
        "def f(x):\n    a = x[x > 0].sum()\n    _ = [None for x[0] in [-1]]\n    return a + x[x > 0].sum()\n",
        "from mypkg import cleaning\ndef f(x):\n    a = x[x > 0].sum()\n    cleaning.fillna(x)\n    return a + x[x > 0].sum()\n",
        "import cleaning\ndef f(x):\n    a = x[x > 0].sum()\n    cleaning.isin(x)\n    return a + x[x > 0].sum()\n",
        "from mypkg import *\ndef f(x):\n    a = x[x > 0].sum()\n    len(x)\n    return a + x[x > 0].sum()\n",
        "def f(x, df, cb):\n    a = x[x > 0].sum()\n    _ = df.loc[:, cb]\n    return a + x[x > 0].sum()\n",
        "def f(x, df, cb):\n    a = x[x > 0].sum()\n    _ = df[cb]\n    return a + x[x > 0].sum()\n",
        "def f(x, df, cb, flag):\n    a = x[x > 0].sum()\n    _ = flag and df.loc[cb]\n    return a + x[x > 0].sum()\n",
        "def f(s, q):\n    return (s == q.get(False)).sum() + (s == q.get(False)).sum()\n",
        "def f(x, df):\n    a = x[x > 0].sum()\n    _ = df.query(\"@x.fill(0)\")\n    return a + x[x > 0].sum()\n",
        "def f(x, imputer):\n    a = x[x > 0].sum()\n    imputer.fillna(x)\n    return a + x[x > 0].sum()\n",
        "def f(x, imputer, flag):\n    a = (x > 0).sum()\n    _ = flag and imputer.fillna(x)\n    return a + (x > 0).sum()\n",
        "def f(x, df, cb, flag):\n    a = x[x > 0].sum()\n    _ = df.loc[cb if flag else 0]\n    return a + x[x > 0].sum()\n",
        "def f(x, df, cb, flag):\n    a = x[x > 0].sum()\n    _ = df.loc[flag and cb]\n    return a + x[x > 0].sum()\n",
        "def f(x):\n    a = x[x > 0].sum()\n    _ = f\"{0:{0:{x.fill(0)}}}\"\n    return a + x[x > 0].sum()\n",
        "class C:\n    def run(self):\n        a = self.df[self.df[\"x\"] > 0][\"a\"].sum()\n        self.drop(\"x\")\n        return a + self.df[self.df[\"x\"] > 0][\"b\"].sum()\n",
        "def f(x, g):\n    a = (x > 0).sum()\n    _ = [v for v in g]\n    return a, (x > 0).sum()\n",
        "def f(x, g):\n    a = (x > 0).sum()\n    _ = [*g]\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    a = (x > 0).sum()\n    pd.Series(g)\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, df, g):\n    a = (x > 0).sum()\n    _ = df[\"x\"].isin(g)\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(g):\n    a = (pd.DataFrame({\"n\": g})[\"n\"] > 0).sum()\n    return a, (pd.DataFrame({\"n\": g})[\"n\"] > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    a = (x > 0).sum()\n    _ = pd.DataFrame([g])\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(it):\n    a = (pd.Series(data=it) > 0).sum()\n    return a, (pd.Series(data=it) > 0).sum()\n",
        "import pandas as pd\ndef f(idx):\n    a = pd.Series(index=idx).isna().sum()\n    return a, pd.Series(index=idx).isna().sum()\n",
        "def f(x, h, lim):\n    u = (h.lo > lim).sum()\n    a = (x > 0).sum()\n    h.between(x, 0, 1)\n    return u, a, (x > 0).sum()\n",
        "def f(x, h):\n    alias = x\n    a = (x > 0).sum()\n    h.between(alias, 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    a = (x > 0).sum()\n    _ = (x > h.lo).sum()\n    h.between(x, 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    a = (x > 0).sum()\n    h.between([x], 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    a = (x > 0).sum()\n    h[\"k\"].quantile([x])\n    return a, (x > 0).sum()\n",
        "def f(x, g):\n    a = (x > 0).sum()\n    assert \"foo\" in g\n    return a, (x > 0).sum()\n",
        "def f(x, g):\n    a = (x > 0).sum()\n    _, (_b,) = [0, g]\n    return a, (x > 0).sum()\n",
        "def f(x, g):\n    out = []\n    a = (x > 0).sum()\n    out[:] = g\n    return a, (x > 0).sum()\n",
        "def f(x, g):\n    d = {**g[(x > 0).sum()], \"k\": (x > 0).sum()}\n    return d\n",
        "def f(x, idx):\n    m = map(x.__setitem__, idx, [-1])\n    a = x[x > 0].sum()\n    _ = [*m]\n    return a, x[x > 0].sum()\n",
        "def f(s, it):\n    a = s.isin(list(it)).sum()\n    return a, s.isin(list(it)).sum()\n",
        "def f(x, it):\n    a = (x > max(it)).sum()\n    return a, (x > max(it)).sum()\n",
        "def f(x, it):\n    a = (x == \",\".join(it)).sum()\n    return a, (x == \",\".join(it)).sum()\n",
        "def f(x, helper):\n    other = x\n    a = (x > 0).sum()\n    helper.array(other)\n    return a + (x > 0).sum()\n",
        "def f(x, worker):\n    a = x[x > 0].sum()\n    worker.join(timeout=5)\n    return a + x[x > 0].sum()\n",
        "def f(x, helper):\n    a = (x > 0).sum()\n    b = (helper.select(x) > 0).sum()\n    return a + b + (x > 0).sum()\n",
        "def f(n):\n    return (\"neg\", \"pos\")[n > 0], (\"neg\", \"pos\")[n > 0]\n",
    ] {
        assert!(check(clean).is_empty(), "expected clean for:\n{clean}");
    }

    // Deeply nested lambdas stay O(N) (no exponential blowup), with a real mask outside the
    // lambdas so the prefilter does not bypass analysis.
    let mut nested = String::from("x");
    for _ in 0..20 {
        nested = format!("x.assign(c=lambda x: {nested})");
    }
    let deep_src = format!(
        "def f(x):\n    a = (x > 0).sum()\n    b = {nested}\n    return a, b, (x > 0).mean()\n"
    );
    assert!(check(&deep_src).is_empty());
}

#[test]
fn repeated_mask_shared_bounds_and_alias_regressions() {
    // Shared scalar bounds on columns of the same live subscripted frame remain reportable.
    for pos in [
        "\
def f(df, cut, end):
    a = df[df[\"d\"] < cut][\"a\"].sum()
    k = df[df[\"d\"].between(cut, end)][\"a\"].sum()
    b = df[df[\"d\"] < cut][\"b\"].sum()
    return a + k + b
",
        "\
def f(df, lo, hi):
    a = df[df[\"x\"].between(lo, hi)][\"a\"].sum()
    c = df[df[\"y\"].between(lo, hi)][\"a\"].sum()
    b = df[df[\"x\"].between(lo, hi)][\"b\"].sum()
    return a + c + b
",
        "\
def f(df):
    n = len(df)
    print(n)
    a = df[df[\"x\"] > 0][\"a\"].sum()
    k = df[df[\"d\"].between(0, n)][\"a\"].sum()
    b = df[df[\"x\"] > 0][\"b\"].sum()
    return a + k + b
",
        "\
def f(df):
    o = df[df[\"k\"] == 1]
    a = df[df[\"x\"] > 0][\"a\"].sum()
    k = df[df[\"d\"].isin(df[\"lo\"])][\"a\"].sum()
    m = df[df[\"d\"].isin(o[\"id\"])][\"a\"].sum()
    b = df[df[\"x\"] > 0][\"b\"].sum()
    return a + k + m + b
",
        "\
def f(df, pat):
    a = df[df[\"x\"] > 0][\"a\"].sum()
    hit = df[\"s\"].str.contains(pat)
    _ = \",\".join(df.columns)
    b = df[df[\"x\"] > 0][\"b\"].sum()
    return a + b, hit
",
        "\
import pandas as pd

def f(df, other: pd.DataFrame):
    a = df[df[\"a\"].isin(other[other[\"k\"] > 0][\"id\"])][\"x\"].sum()
    b = df[df[\"a\"].isin(other[other[\"k\"] > 0][\"id\"])][\"y\"].sum()
    return a + b
",
        "\
import pandas as pd

def f(df, path):
    o = pd.read_csv(path)
    o = o.dropna()
    g = df.groupby(\"k\").sum()
    a = df[df[\"x\"] > 0][\"a\"].sum()
    _ = df[\"a\"].isin(o[\"ids\"])
    _ = df[\"a\"].isin(g[\"ids\"])
    b = df[df[\"x\"] > 0][\"b\"].sum()
    return a + b
",
        "\
def f(x):
    _unused = (x.fill(0) for _ in [1])
    a = (x > 0).sum()
    return a, (x > 0).sum()
",
        "\
def f(df):
    cut = compute(df)
    a = df[df[\"a\"] > cut][\"b\"].sum()
    c = df[df[\"a\"] > cut][\"c\"].sum()
    return a, c
",
        "\
def f(x):
    thr = otsu(x)
    a = x[x > thr].mean()
    total = x.sum()
    b = x[x > thr].max()
    return a, total, b
",
        "\
import pandas as pd

def f(path):
    df = pd.read_csv(path)
    a = df[df.price > 1][\"qty\"].sum()
    n = df.dropna()
    return a, n, df[df.price > 1][\"tax\"].sum()
",
        "\
def f(df):
    a = (df.price > 1).sum()
    b = (df.price > 1).mean()
    return a, b
",
        "def f(df):\n    head = df.head()\n    lo = df.loc[df.v > 0, \"b\"].mean()\n    hi = df.loc[df.v > 0, \"c\"].mean()\n    return head, lo, hi\n",
        "def f(df):\n    s = df.price.add(1)\n    a = df[df.price > 1][\"qty\"].mean()\n    b = df[df.price > 1][\"qty\"].sum()\n    return a, b, s\n",
        "import numpy as np\ndef f(x):\n    x[0] = np.nan\n    return x[x > 0].mean(), x[x > 0].sum()\n",
        "def f(df, flag):\n    lo = df[df.a > 0][\"b\"].sum()\n    y = df[\"c\"].mean() if flag else 0\n    hi = df[df.a > 0][\"c\"].sum()\n    return lo, hi, y\n",
    ] {
        let diags = check(pos);
        assert_eq!(diags.len(), 1, "expected hit for:\n{pos}");
        let _ = apply_unsafe_diags(pos, &diags);
    }
}

#[test]
fn repeated_mask_large_literal_and_nan_regressions() {
    let big_list = format!(
        "[{}]",
        (0..70)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    for pos in [
        format!(
            "def f(x):\n    a = (x > 0).sum()\n    _ = {big_list}.copy()\n    return a, (x > 0).mean()\n"
        ),
        format!(
            "def f(df):\n    lo = df[df.a > 0][\"b\"].sum()\n    _ = {big_list}.copy()\n    hi = df[df.a > 0][\"c\"].sum()\n    return lo, hi\n"
        ),
    ] {
        let diags = check(&pos);
        assert_eq!(diags.len(), 1, "expected hit for:\n{pos}");
        let _ = apply_unsafe_diags(&pos, &diags);
    }
    // Writing `np.nan` into an array must not alias `np` into the array's component.
    let nan_assert = "\
import numpy as np

def f(load):
    X = load()
    X[0] = np.nan
    assert not np.all(np.isnan(X), axis=0).any()
    assert np.any(np.isnan(X), axis=0).all()
";
    assert_eq!(check(nan_assert).len(), 1);
}

#[test]
fn repeated_mask_unproven_iterable_no_hoist() {
    // Cyclic dict subscript, 2-hop/mutated dict subscript, `dict(ids=g)["ids"]`, unannotated
    // config subscript, scalar `.iloc[0, 0]`, loop-rebound leaf, unpacked leaf values, dict
    // union `|`, and `Collection[str]` must not hoist.
    for no_hoist in [
        "def f(s):\n    d = {\"ids\": [1]}\n    d = {\"ids\": d[\"ids\"]}\n    return s.isin(d[\"ids\"]).sum(), s.isin(d[\"ids\"]).sum()\n",
        "def f(s, config):\n    return s.isin(config[\"ids\"]).sum(), s.isin(config[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, config: pd.DataFrame):\n    return s.isin(config.iloc[0, 0]).sum(), s.isin(config.iloc[0, 0]).sum()\n",
        "import pandas as pd\ndef f(s, config: pd.DataFrame):\n    return s.isin(config.iloc[~0, 0]).sum(), s.isin(config.iloc[~0, 0]).sum()\n",
        "import pandas as pd\ndef f(s, config: pd.Series):\n    return s.isin(config[\"ids\"]).sum(), s.isin(config[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, it):\n    cfg = pd.concat([pd.Series({\"ids\": it})])\n    return s.isin(cfg[\"ids\"]).sum(), s.isin(cfg[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, path):\n    cfg = pd.read_pickle(path)\n    return s.isin(cfg[\"ids\"]).sum(), s.isin(cfg[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, cfg: pd.Series, sel):\n    _ = cfg[sel > 0]\n    return s.isin(cfg[\"ids\"]).sum(), s.isin(cfg[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, cfg: pd.DataFrame, code):\n    return s.isin(cfg.loc[code == 1, \"ids\"]).sum(), s.isin(cfg.loc[code == 1, \"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, df: pd.DataFrame):\n    config = df.pipe(lambda d: d.iloc[0])\n    return s.isin(config[\"ids\"]).sum(), s.isin(config[\"ids\"]).sum()\n",
        "def f(s, db):\n    o = db.query(\"select ids\")\n    return s.isin(o[\"ids\"]).sum(), s.isin(o[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, df: pd.DataFrame):\n    o = df.head().to_dict()\n    return s.isin(o[\"ids\"]).sum(), s.isin(o[\"ids\"]).sum()\n",
        "def f(s, g, n):\n    table = ({\"ids\": g}, {\"ids\": g})\n    o = table[n > 0]\n    return s.isin(o[\"ids\"]).sum(), s.isin(o[\"ids\"]).sum()\n",
        "ids = [1]\nfrom config import *\ndef f(s):\n    return s.isin(ids).sum(), s.isin(ids).sum()\n",
        "def f(s, g):\n    vals = [1, 2]\n    for _ in range(2):\n        a = s.isin({\"ids\": vals}[\"ids\"]).sum()\n        b = s.isin({\"ids\": vals}[\"ids\"]).sum()\n        vals = g\n    return a, b\n",
        "def f(s, g):\n    data = {\"ids\": g}\n    a1 = data\n    a2 = a1\n    return s.isin(a2[\"ids\"]).sum(), s.isin(a2[\"ids\"]).sum()\n",
        "def f(s, g):\n    vals, _ = (g, 1)\n    return s.isin({\"ids\": vals}[\"ids\"]).sum(), s.isin({\"ids\": vals}[\"ids\"]).sum()\n",
        "def f(df, g):\n    return df.isin({} | {\"a\": g}).sum(), df.isin({} | {\"a\": g}).sum()\n",
        "from collections.abc import Collection\ndef f(df, cols: Collection[str]):\n    return df.isin(cols).sum(), df.isin(cols).sum()\n",
        "def f(s):\n    data = {\"ids\": [1]}\n    data[\"ids\"] = iter([1])\n    return s.isin(data[\"ids\"]).sum(), s.isin(data[\"ids\"]).sum()\n",
        "def f(s, g):\n    return s.isin(dict(ids=g)[\"ids\"]).sum(), s.isin(dict(ids=g)[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, cfg: pd.DataFrame):\n    return s.isin(cfg.loc[len(cfg) > 0, \"ids\"]).sum(), s.isin(cfg.loc[len(cfg) > 0, \"ids\"]).sum()\n",
        "import pandas as pd\ndef f(df: pd.DataFrame, other: pd.DataFrame, s):\n    df = other[df[\"x\"] > 0]\n    return s.isin(df[\"ids\"]).sum(), s.isin(df[\"ids\"]).sum()\n",
        "def f(s, cfg, n):\n    _ = cfg[n > 0]\n    return s.isin(cfg[\"ids\"]).sum(), s.isin(cfg[\"ids\"]).sum()\n",
        "def f(s, cfg, other):\n    _ = cfg[other[\"n\"] > 0]\n    return s.isin(cfg[\"ids\"]).sum(), s.isin(cfg[\"ids\"]).sum()\n",
        "def f(s, cfg, n):\n    _ = cfg.loc[n > 0, \"a\"]\n    return s.isin(cfg[\"ids\"]).sum(), s.isin(cfg[\"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, df: pd.DataFrame):\n    return s.isin(df.loc[df.copy == df.copy, \"ids\"]).sum(), s.isin(df.loc[df.copy == df.copy, \"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, df: pd.DataFrame):\n    return s.isin(df.loc[df[\"n\"] @ df[\"n\"] > 0, \"ids\"]).sum(), s.isin(df.loc[df[\"n\"] @ df[\"n\"] > 0, \"ids\"]).sum()\n",
        "import pandas as pd\ndef f(s, df: pd.DataFrame):\n    return s.isin(df.loc[(not df[\"n\"].values) == True, \"ids\"]).sum(), s.isin(df.loc[(not df[\"n\"].values) == True, \"ids\"]).sum()\n",
        "def f(s, cfg):\n    return s.isin(cfg.columns).sum(), s.isin(cfg.columns).sum()\n",
        "def f(cfg):\n    _ = cfg[cfg.index != \"ids\"]\n    return cfg[\"s\"].isin(cfg[\"ids\"]).sum(), cfg[\"s\"].isin(cfg[\"ids\"]).sum()\n",
    ] {
        let diags = check(no_hoist);
        assert_eq!(diags.len(), 1, "{no_hoist}");
        assert!(diags[0].fix.is_none(), "expected no fix for:\n{no_hoist}");
    }
}

#[test]
fn repeated_mask_alias_and_nested_iteration_barriers() {
    // Helper `.isin([x]).sum()`, wrapper aliases, multi-target/for/match/comp/table-index
    // aliases, nested iteration, DataFrame nested-data fallthrough, loop-rebound dicts, and
    // scalar-index receivers (`str`, `tuple[str, str]`).
    for clean in [
        "def f(x, h):\n    a = (x > 0).sum()\n    _ = h.isin([x]).sum()\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    a = (x > 0).sum()\n    _ = [h.between(y, 0, 1) for y in [x]]\n    return a, (x > 0).sum()\n",
        "def f(x, it):\n    a = (x > 0).sum()\n    _ = [v for (v,), in [(it,)]]\n    return a, (x > 0).sum()\n",
        "def f(x, m, flag):\n    a = (x > 0).sum()\n    _ = flag and {**m}\n    return a, (x > 0).sum()\n",
        "def f(x, m, sink):\n    a = (x > 0).sum()\n    return sink(**m, b=(x > 0).sum()), a\n",
        "def f(x, Box):\n    box = Box(x)\n    a = x[x > 0].sum()\n    box.copy()\n    return a, x[x > 0].sum()\n",
        "def f(x, Box):\n    box = Box(x)\n    other = box\n    a = x[x > 0]\n    other.copy()\n    return a, x[x > 0]\n",
        "def f(x, Box):\n    boxes = [Box(x)]\n    b = boxes[0]\n    a = x[x > 0].sum()\n    b.copy()\n    return a, x[x > 0].sum()\n",
        "def f(x, Box):\n    box = Box(x)\n    a = (x > box.limit).sum()\n    box.copy()\n    return a, (x > box.limit).sum()\n",
        "def f(x, Box):\n    pair = Box(x)\n    other = pair.inner\n    a = x[x > other.limit].sum()\n    other.copy()\n    return a, x[x > other.limit].sum()\n",
        "def f(x, Box, fallback):\n    box = Box(x)\n    b = box or fallback\n    a = (x > b.limit).sum()\n    b.copy()\n    return a, (x > b.limit).sum()\n",
        "def f(buf):\n    a = buf.data[buf.data > 1].sum()\n    buf.shift(1)\n    return a, buf.data[buf.data > 1].sum()\n",
        "def f(buf):\n    alias = buf\n    a = (buf.data > 1).sum()\n    alias.shift(1)\n    return a, (buf.data > 1).sum()\n",
        "def f(buf):\n    a = (buf.data > 1).sum()\n    [buf][0].shift(1)\n    return a, (buf.data > 1).sum()\n",
        "def f(buf):\n    a = buf[buf.data > 0].sum()\n    buf.shift(1)\n    return a, buf[buf.data > 0].sum()\n",
        "def f(x, box):\n    ys = [box]\n    a = x[x > box.limit].sum()\n    ys[0].shift(1)\n    return a, x[x > box.limit].sum()\n",
        "def f(x, h):\n    aliases = ([x] * 2) * 2\n    a = (x > 0).sum()\n    h.between(aliases[0], 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(h, box):\n    h.b = box\n    a = (box.data > h.limit).sum()\n    h.b.shift(1)\n    return a, (box.data > h.limit).sum()\n",
        "def f(h, box):\n    h.b = box\n    a = (box.data > 1).sum()\n    u = (h.flag > 0).sum()\n    h.b.shift(1)\n    return a, u, (box.data > 1).sum()\n",
        "def f(a):\n    x = (a.b.c.d.e.val > 1).sum()\n    a.b.c.d.e.shift(1)\n    return x, (a.b.c.d.e.val > 1).sum()\n",
        "def f(buf, n):\n    items = [buf] * 2\n    alias = items[n > 0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(box, buf, n):\n    box.items = [buf, buf]\n    a = (buf.data > 0).sum()\n    box.items[n > 0].shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(boxes):\n    x = (boxes[0].b.val > 1).sum()\n    boxes[0].b.shift(1)\n    return x, (boxes[0].b.val > 1).sum()\n",
        "def f(boxes):\n    x = (boxes[0].val > 1).sum()\n    boxes[0].shift(1)\n    return x, (boxes[0].val > 1).sum()\n",
        "def f(boxes):\n    x = (boxes[0].val > 1).sum()\n    boxes.copy().shift(1)\n    return x, (boxes[0].val > 1).sum()\n",
        "def f(h):\n    temp = h.a\n    h.b = temp\n    x = (h.a.val > 1).sum()\n    h.b.shift(1)\n    return x, (h.a.val > 1).sum()\n",
        "def f(x, Box):\n    a = Box(x)[(x > 0).mean()].copy()\n    return a, (x > 0).mean()\n",
        "def f(x, Box):\n    a = Box(x)[(x > 0).mean()].inner.copy()\n    return a, (x > 0).mean()\n",
        "def f(x, df):\n    a = (x > 0).sum()\n    _ = df[df[\"callback\"].max()]\n    return a, (x > 0).sum()\n",
        "def f(df, cb):\n    df[0] = 1\n    a = (df[\"x\"] > 0).sum()\n    _ = df[cb]\n    return a, (df[\"x\"] > 0).sum()\n",
        "def f(h, buf):\n    h.a = h.b = buf\n    a = (h.a.data > 0).sum()\n    h.b.shift(1)\n    return a, (h.a.data > 0).sum()\n",
        "def f(h):\n    h.b = h.b.get(0, h.a)\n    a = (h.a.data > 0).sum()\n    h.b.shift(1)\n    return a, (h.a.data > 0).sum()\n",
        "def f(h):\n    h.b = GLOBAL_BOX\n    a = (GLOBAL_BOX.val > 1).sum()\n    h.b.shift(1)\n    return a, (GLOBAL_BOX.val > 1).sum()\n",
        "def f(box, buf, n):\n    box.items = [buf]\n    items = box.items * 2\n    alias = items[n > 0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(h, buf):\n    tmp = h.a = buf\n    h.b = tmp\n    a = (h.a.data > 0).sum()\n    h.b.shift(1)\n    return a, (h.a.data > 0).sum()\n",
        "def f(h):\n    h.a[0] = h.b\n    a = (h.b.val > 0).sum()\n    h.a.shift(1)\n    return a, (h.b.val > 0).sum()\n",
        "import pandas as pd\ndef f(x, Box):\n    df = pd.DataFrame({\"box\": [Box(x)]})\n    obj = df[\"box\"].item()\n    a = (x > 0).sum()\n    obj.copy()\n    return a, (x > 0).sum()\n",
        "def f(x, Box):\n    box = Box(x)\n    a = (x > 0).sum()\n    [box][0].copy()\n    return a, (x > 0).sum()\n",
        "def f(x, Box):\n    box = Box(x)\n    other = box.sum()\n    a = (x > 0).sum()\n    other.copy()\n    return a, (x > 0).sum()\n",
        "def f(x, Box):\n    box = Box(x)\n    d = {}\n    d[box] = 1\n    b, = d\n    a = (x > 0).sum()\n    b.copy()\n    return a, (x > 0).sum()\n",
        "def f(x, Box):\n    xs = [Box(x)]\n    ys = []\n    zs = xs + ys\n    b = zs[0]\n    a = (x > 0).sum()\n    b.copy()\n    return a, (x > 0).sum()\n",
        "def f(x, Box):\n    d1 = {Box(x): 1}\n    d2 = {}\n    d3 = d1 | d2\n    b, = d3\n    a = (x > 0).sum()\n    b.copy()\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    a = (x > 0).sum()\n    _ = h.between(0, 1, inplace=True)\n    return a, (x > 0).sum()\n",
        "cb = 0\nfrom callbacks import *\ndef f(x, df):\n    a = (x > 0).sum()\n    _ = df.loc[cb]\n    return a + (x > 0).sum()\n",
        "def f(x, make_dict, n):\n    s = make_dict()\n    _ = s[n > 0]\n    a = (x > 0).sum()\n    _ = x.isin(s[\"ids\"])\n    return a, (x > 0).sum()\n",
        "def f(df, m):\n    a = df[df[\"x\"] == {**m}][\"a\"].sum()\n    b = df[df[\"x\"] == {**m}][\"b\"].sum()\n    return a + b\n",
        "def f(x, it):\n    a = (x > 0).sum()\n    _ = dict([it])\n    return a, (x > 0).sum()\n",
        "def f(df, x, other, g):\n    for _ in range(2):\n        a = (x > 0).sum()\n        _ = df[\"a\"].isin(other[\"id\"])\n        b = (x > 0).sum()\n        other = {\"id\": g}\n    return a, b\n",
        "import pandas as pd\ndef f(x, g):\n    a = (x > 0).sum()\n    _ = pd.DataFrame(list([g]))\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    a = (x > 0).sum()\n    _ = pd.DataFrame({\"ids\": [g]}[\"ids\"])\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    a = (x > 0).sum()\n    _ = pd.DataFrame([g] + [1])\n    return a, (x > 0).sum()\n",
        "def f(n):\n    return \"ab\"[n > 0], \"ab\"[n > 0]\n",
        "def f(n, words: tuple[str, str]):\n    return words[n > 0], words[n > 0]\n",
        "def f(x, y, n, h):\n    alias = (y, x)[n > 0]\n    a = (x > 0).sum()\n    h.between(alias, -5, 0)\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    for _, y in [(0, x), (0, 0)]:\n        a = (x > 0).sum()\n        h.between(y, 0, 1)\n        return a, (x > 0).sum()\n",
        "def f(x, h):\n    y = max([x])\n    a = (x > 0).sum()\n    h.between(y, 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    y = [i for i in [x]][0]\n    a = (x > 0).sum()\n    h.between(y, 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(x, h):\n    match [x]:\n        case [y]:\n            a = (x > 0).sum()\n            h.between(y, 0, 1)\n            return a, (x > 0).sum()\n",
        "def f(df, vals: list[int], h):\n    a = df[\"x\"].isin(vals).sum()\n    _ = h.isin(vals).sum()\n    return a, df[\"x\"].isin(vals).sum()\n",
        "def f(x, h):\n    y = z = x\n    print(\"ok\")\n    a = (x > 0).sum()\n    h.between(y, 0, 1)\n    return a, (x > 0).sum(), z\n",
        "def f(x, h, flag):\n    alias = x or []\n    if flag:\n        a = (x > 0).sum()\n        h.between(alias, 0, 1)\n        return a, (x > 0).sum()\n",
        "def f(x, df, g):\n    a = (x > 0).sum()\n    _ = df[\"x\"].isin(g or [v for v in [1]])\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    cols: dict[str, object] = {\"n\": g}\n    a = (x > 0).sum()\n    _ = pd.DataFrame(cols)\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    a = (x > 0).sum()\n    _ = pd.DataFrame(dict(n=g))\n    return a, (x > 0).sum()\n",
        "import pandas as pd\ndef f(x, ids: list[int], gen):\n    def swap():\n        nonlocal ids\n        ids = gen\n    swap()\n    a = (x > 0).sum()\n    _ = pd.Series(ids)\n    return a, (x > 0).sum()\n",
        "from collections.abc import Iterator\ndef f(x, df, cols: dict[str, Iterator[int]]):\n    a = (x > 0).sum()\n    _ = df.isin(cols)\n    return a, (x > 0).sum()\n",
        "def f(x, box, h):\n    alias = box.get(\"missing\", x)\n    a = (x > 0).sum()\n    h.between(alias, 0, 1)\n    return a, (x > 0).sum()\n",
        "def f(df, x):\n    a = (df[\"x\"] > x).sum()\n    _ = df[\"h\"].quantile(x)\n    return a, (df[\"x\"] > x).sum()\n",
        "def f(df):\n    a = (df[\"a\"] > 0).sum()\n    _ = df[\"a\"].between(df, 1)\n    return a, (df[\"a\"] > 0).sum()\n",
        "import pandas as pd\ndef f(x, g):\n    rows = [[1]]\n    rows.append(g)\n    a = (x > 0).sum()\n    _ = pd.DataFrame(rows)\n    return a, (x > 0).sum()\n",
        "def f(x, y, Box):\n    box = Box(x)\n    a = (x > 0).sum()\n    box[y > 0][\"k\"].copy()\n    return a, (x > 0).sum()\n",
        "def f(h):\n    h.a[0] = h.b\n    a = (h.b.val > 0).sum()\n    h.a[0].shift(1)\n    return a, (h.b.val > 0).sum()\n",
        "def f(h):\n    h[0] = h.b\n    a = (h.b.val > 0).sum()\n    h[0].shift(1)\n    return a, (h.b.val > 0).sum()\n",
        "def f(x, Box):\n    box = Box(x)\n    other = box[\"k\"].size()\n    a = (x > 0).sum()\n    other.copy()\n    return a, (x > 0).sum()\n",
        "def f(buf):\n    def current(b=buf):\n        return b\n    alias = current()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
    ] {
        assert!(check(clean).is_empty(), "expected clean for:\n{clean}");
    }
}

#[test]
fn repeated_mask_closure_and_postfix_barriers() {
    for clean in [
        "def f(buf):\n    fns = [lambda: buf]\n    alias = fns[0]()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(h):\n    h[\"k\"] = h.b\n    a = (h.b.val > 0).sum()\n    h[\"k\"].shift(1)\n    return a, (h.b.val > 0).sum()\n",
        "def f(h):\n    h[\"k\"] = h.b[0]\n    a = (h.b.val > 0).sum()\n    h[\"k\"].shift(1)\n    return a, (h.b.val > 0).sum()\n",
        "def f(buf, other, flag):\n    if flag:\n        def current(): return buf\n    else:\n        def current(): return other\n    alias = current()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    out = []\n    def fill(): out.append(buf)\n    fill()\n    alias = out[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    def current(): return buf\n    fns = []\n    fns.append(current)\n    alias = fns[0]()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "import pandas as pd\ndef f(x, Box):\n    df = pd.DataFrame({\"g\": [1], \"box\": [Box(x)]})\n    g = df.groupby(\"g\").max()\n    obj = g[\"box\"].item()\n    a = (x > 0).sum()\n    obj.copy()\n    return a, (x > 0).sum()\n",
        "def f(buf):\n    def current():\n        return buf\n    alias = current()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "import numpy as np\ndef f(x):\n    return np.isfinite(x, where=x > 0).sum(), np.isfinite(x, where=x > 0).sum()\n",
        "import numpy as np\ndef f(x):\n    return x[np.isfinite(x, where=x > 0) == True], x[np.isfinite(x, where=x > 0) == True]\n",
        "def f(buf):\n    alias = None\n    def set_it():\n        nonlocal alias\n        alias = buf\n    set_it()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf, flag):\n    alias = None\n    def set_it():\n        if flag:\n            alias = buf\n        else:\n            nonlocal alias\n    set_it()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    alias = None\n    def set_it():\n        nonlocal alias\n        _ = (alias := buf)\n    set_it()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    fns = []\n    def get_buf(): return buf\n    def register(): fns.append(get_buf)\n    register()\n    alias = fns[0]()\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    out = []\n    def fill(): out.append(buf)\n    def run(): fill()\n    run()\n    alias = out[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(out): out.append(buf)\n    give(items)\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(b): items.append(b)\n    give(buf)\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(out, b): out.append(b)\n    give(items, buf)\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(h):\n    def bind(): h[\"k\"] = h.b\n    bind()\n    a = (h.b.val > 0).sum()\n    h[\"k\"].shift(1)\n    return a, (h.b.val > 0).sum()\n",
        "def f(h, ok):\n    h[\"k\"] = h.b if ok else h.c\n    a = (h.b.data > 0).sum()\n    h[\"k\"].shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    h[\"k\"] = h.b or h.c\n    a = (h.b.data > 0).sum()\n    h[\"k\"].shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    h[\"k\"] = h.b\n    h[\"j\"] = h[\"k\"]\n    a = (h.b.data > 0).sum()\n    h[\"j\"].shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    g = h\n    g[\"k\"] = h.b\n    a = (h.b.data > 0).sum()\n    h[\"k\"].shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    h[\"x\"][\"k\"] = h.b\n    a = (h.b.data > 0).sum()\n    h[\"x\"][\"k\"].shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    h[\"k\"] = h.b\n    a = (h.b.data > 0).sum()\n    h[\"k\"][\"j\"].shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    a = (h.b.data > 0).sum()\n    h.c.copy().b.shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "import numpy as np\ndef f(h):\n    a = (h.b.data > 0).sum()\n    np.asarray(h.b).shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "import numpy as np\ndef f(x, make_box):\n    box = make_box(x)\n    a = (x > 0).sum()\n    np.asarray(box).shift(1)\n    return a, (x > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(b): items.append(b)\n    def register(): give(buf)\n    register()\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def reg():\n        b = buf\n        items.append(b)\n    reg()\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(out):\n        o = out\n        o.append(buf)\n    give(items)\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(h):\n    def wire(a, b): a.x = b\n    wire(h, h.b)\n    a = (h.b.data > 0).sum()\n    h.x.shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    def wire(a, b): a.x = b\n    alias = h.b\n    wire(h, alias)\n    a = (h.b.data > 0).sum()\n    h.x.shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(h):\n    wire = lambda: setattr(h, \"x\", h.b)\n    wire()\n    a = (h.b.data > 0).sum()\n    h.x.shift(1)\n    return a, (h.b.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    give = lambda b: items.append(b)\n    give(buf)\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(x, y, flag):\n    items = []\n    def a(p): items.append(p); flag and b(p)\n    def b(p): c(p)\n    def c(p): a(p)\n    a(y); b(x)\n    alias = items[-1]\n    lo = (x.data > 0).sum()\n    alias.shift(1)\n    return lo, (x.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(out, b=buf): out.append(b)\n    give(items)\n    a = (buf.data > 0).sum()\n    items[0].shift(1)\n    return a, (buf.data > 0).sum()\n",
        "def f(df, x):\n    def cb(_):\n        x.fill(0)\n        return slice(None)\n    a = df.loc[cb, x > 0]\n    return a, (x > 0).sum()\n",
        "def f(h):\n    def wire(d, val): d[\"k\"] = val\n    wire(h, h.b)\n    lo = (h.b.data > 0).sum()\n    h[\"k\"].shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(h):\n    def give(out, b): out.append(b)\n    give(h.box, h.b)\n    lo = (h.b.data > 0).sum()\n    h.box.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(h, other, flag):\n    def wire(p):\n        d = h\n        if flag: d = p\n        d.x = h.b\n    wire(other)\n    lo = (h.b.data > 0).sum()\n    h.x.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(h):\n    def wire():\n        d = h.sub\n        d[\"k\"] = h.b\n    wire()\n    lo = (h.b.data > 0).sum()\n    h.sub.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(buf, h):\n    items = []\n    f1 = h.cb = lambda b: items.append(b)\n    h.cb(buf)\n    alias = items[0]\n    lo = (buf.data > 0).sum()\n    alias.shift(1)\n    return lo, (buf.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(b): items.append(b)\n    funcs = [give]\n    funcs[0](buf)\n    alias = items[0]\n    lo = (buf.data > 0).sum()\n    alias.shift(1)\n    return lo, (buf.data > 0).sum()\n",
        "def f(h):\n    d = h.sub\n    d[\"k\"] = h.b\n    lo = (h.b.data > 0).sum()\n    h.sub.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(h):\n    d = h.box\n    d.append(h.b)\n    lo = (h.b.data > 0).sum()\n    h.box.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(h):\n    def wire():\n        d = h.box\n        d.append(h.b)\n    wire()\n    lo = (h.b.data > 0).sum()\n    h.box.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(h, other):\n    def wire(d):\n        d = h\n        d.x = h.b\n    wire(other)\n    lo = (h.b.data > 0).sum()\n    h.x.shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(x):\n    class Base:\n        def __init_subclass__(cls): x.fill(0)\n    a = (x > 0).sum()\n    type(\"Tmp\", (Base,), {})\n    return a, (x > 0).sum()\n",
        "def f(x, obj):\n    a = (x > 0).sum()\n    _ = hasattr(obj, \"prop\")\n    return a, (x > 0).sum()\n",
        "def f(buf):\n    items = []\n    def give(out, b): out.append(b)\n    def reg(b): give(items, b)\n    reg(buf)\n    alias = items[0]\n    a = (buf.data > 0).sum()\n    alias.shift(2)\n    return a, (buf.data > 0).sum()\n",
        "def f(h):\n    out = []\n    def wire(a, b):\n        out.append(a)\n        a.x = b\n    wire(h, h.b)\n    lo = (h.b.data > 0).sum()\n    h.x.shift(1)\n    return lo, (h.b.data > 0).sum(), out\n",
        "def f(h):\n    def wire():\n        d = h\n        d[\"k\"] = h.b\n    wire()\n    lo = (h.b.data > 0).sum()\n    h[\"k\"].shift(1)\n    return lo, (h.b.data > 0).sum()\n",
        "def f(buf):\n    items = []\n    f1 = f2 = lambda b: items.append(b)\n    f1(buf)\n    alias = items[0]\n    lo = (buf.data > 0).sum()\n    alias.shift(1)\n    return lo, (buf.data > 0).sum()\n",
        "def f(x: int, y: int):\n    return (x > 0) & (y > 0), (x > 0) & (y > 0)\n",
    ] {
        assert!(check(clean).is_empty(), "expected clean for:\n{clean}");
    }
    for hit in [
        "def f(df):\n    lo = df[df.a > 0][\"b\"].sum()\n    total = df[\"v\"].sum()\n    hi = df[df.a > 0][\"c\"].sum()\n    return lo / total, hi / total\n",
        "def summarize(orders, users):\n    def pair():\n        return orders, users\n    low = orders[orders.amount > 100][\"qty\"].sum()\n    n_users = users[\"id\"].nunique()\n    high = orders[orders.amount > 100][\"price\"].sum()\n    return low, high, n_users\n",
        "def f(df):\n    df[\"k\"] = df.price\n    lo = df[df.a > 0][\"b\"].sum()\n    _ = df[\"v\"].mean()\n    hi = df[df.a > 0][\"c\"].sum()\n    return lo, hi\n",
        "def f(df):\n    a = df[\"w\"] * ((df[\"x\"] > 0) & (df[\"y\"] > 0))\n    b = df[\"v\"] * ((df[\"x\"] > 0) & (df[\"y\"] > 0))\n    return a, b\n",
        "def f(x):\n    return -(~(x > 0)), -(~(x > 0))\n",
        "def f(x):\n    return x[x[:, 0] > 0, 1], x[x[:, 0] > 0, 2]\n",
        "def f(x):\n    return x[:, x[0, :] > 0], x[:, x[0, :] > 0]\n",
        "from numpy import isfinite\ndef f(x):\n    return isfinite(x).sum(), isfinite(x).mean()\n",
        "def f(df, other):\n    def helper(x): return x[\"a\"].sum()\n    u = helper(df)\n    v = helper(other)\n    lo = df[df.a > 0][\"b\"].sum()\n    _ = other[\"v\"].nunique()\n    hi = df[df.a > 0][\"c\"].sum()\n    return lo, hi, u, v\n",
        "def f(df):\n    res = {}\n    def rec(s): res[\"p\"] = s.mean()\n    rec(df[\"p\"])\n    a = df[df.a > 0][\"b\"].sum()\n    m = df[\"v\"].mean()\n    return a, m, df[df.a > 0][\"c\"].sum(), res\n",
        "def f(df):\n    res = {}\n    def rec(out, s): out[\"p\"] = s.mean()\n    rec(res, df[\"p\"])\n    lo = df[df.a > 0][\"b\"].sum()\n    m = df[\"v\"].mean()\n    return lo, m, df[df.a > 0][\"c\"].sum(), res\n",
        "def f(df, other):\n    def setc(d, v): d[\"k\"] = v\n    setc(df, other[\"price\"])\n    lo = df[df.a > 0][\"b\"].sum()\n    m = df[\"v\"].mean()\n    return lo, m, df[df.a > 0][\"c\"].sum()\n",
        "def f(df):\n    res = []\n    def rec(o, s): o.append(s)\n    rec(res, df.p)\n    lo = df[df.a > 0][\"b\"].sum()\n    m = df[\"v\"].mean()\n    return lo, m, df[df.a > 0][\"c\"].sum(), res\n",
        "def f(df, other):\n    df[\"k\"] = other\n    lo = (df.a > 0).sum()\n    _ = df[\"k\"].shift(1)\n    hi = (df.a > 0).sum()\n    return lo, hi\n",
    ] {
        assert_eq!(check(hit).len(), 1, "expected 1 hit for:\n{hit}");
    }
}
