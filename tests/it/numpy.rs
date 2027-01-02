use std::path::Path;
use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("numpy/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

fn rewrite(rule: &str, before: &str, after: &str) {
    let source = format!("import numpy as np\n{before}\n");
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 1, "{source}");
    let (fixed, count) = apply_fixes(&source, &diagnostics, true);
    assert_eq!(count, 1);
    assert_eq!(fixed, format!("import numpy as np\n{after}\n"));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn ufunc_where_without_out() {
    let rule = "ufunc-where-without-out";
    let source = "import numpy as np\nfrom numpy import log as ln\nnp.absolute(x, where=m)\nnp.exp(x, where=m)\nnp.expm1(x, where=m)\nnp.isfinite(x, where=m)\nln(x, where=False)\nnp.log1p(x, where=m)\nnp.sqrt(x, where=m)\nnp.add(x, y, where=m)\nnp.divide(x, y, where=m)\nnp.multiply(x, y, where=m)\nnp.true_divide(x, y, where=m)\n";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 11);
    for diagnostic in diagnostics {
        let span =
            &source[usize::from(diagnostic.range.start())..usize::from(diagnostic.range.end())];
        assert!(span == "where=m" || span == "where=False");
        assert!(diagnostic.fix.is_none());
        assert_eq!(diagnostic.rule.severity, xpx::registry::Severity::Warning);
    }
    let negatives = "import numpy as np\nimport other\nfrom numpy import log as ln\nnp.sqrt(x)\nnp.sqrt(x, where=True)\nnp.sqrt(x, where=m, out=None)\nnp.sqrt(x, buf, where=m)\nnp.add(x, y, buf, where=m)\nnp.sqrt(where=m)\nnp.add(x, where=m)\nnp.sqrt(x, *args, where=m)\nnp.sqrt(x, where=m, **kw)\nnp.add.reduce(x, where=m)\nnp.sum(x, where=m)\nnp.where(m, x, y)\nnp.sin(x, where=m)\nnp.modf(x, where=m)\nother.sqrt(x, where=m)\ndef shadow(np, ln):\n    np.sqrt(x, where=m)\n    ln(x, where=m)\n";
    assert!(check(rule, negatives).is_empty());
    assert!(
        check(
            rule,
            "import numpy as np\nnp = other\nnp.sqrt(x, where=m)\n"
        )
        .is_empty()
    );
}

#[test]
fn almost_equal_assert() {
    let rule = "almost-equal-assert";
    rewrite(
        rule,
        "np.testing.assert_array_almost_equal(result, expected, decimal=4)",
        "np.testing.assert_allclose(result, expected, rtol=0, atol=1.5e-4)",
    );
    let source = "from numpy.testing import assert_approx_equal, assert_allclose\nassert_approx_equal(a,b)\nassert_approx_equal(a,b, significant=4)\nif False:\n    from numpy import *\n";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    assert!(
        apply_fixes(source, &diagnostics, true)
            .0
            .contains("assert_allclose(a, b, rtol=1e-6)")
    );
    assert!(diagnostics[1].fix.is_none());
    assert!(
        check(
            rule,
            "import numpy as np\nfrom other import *\nnp.testing.assert_almost_equal(a,b)"
        )
        .is_empty()
    );
    assert!(
        check(
            rule,
            "from numpy.testing import assert_almost_equal\nassert_almost_equal(a,b)"
        )[0]
        .fix
        .is_none()
    );
}

#[test]
fn append_flattens() {
    let rule = "append-flattens";
    let diagnostics = check(
        rule,
        "import numpy as xp
xp.append(m, [[5, 5]])
xp.insert(m, 0, [[1]])
xp.append(m, [[5, 5]], axis=0)
xp.append(m, [5, 5])
def f(xp): xp.append(m, [[5, 5]])",
    );
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn arange_float_step() {
    let rule = "arange-float-step";
    rewrite(
        rule,
        "ticks = np.arange(0, 1, 0.1)",
        "ticks = np.linspace(0, 1, int(round((1 - 0) / 0.1)), endpoint=False)",
    );
    rewrite(
        rule,
        "np.arange(1, 0, step=-0.1)",
        "np.linspace(1, 0, int(round((0 - 1) / -0.1)), endpoint=False)",
    );
    let diagnostics = check(
        rule,
        "import numpy as np
np.arange(0, 1, .015625)
np.arange(0, 1, step=1e-1, dtype=float)
np.arange(0, 1, 0.50)",
    );
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn argument_in_wrong_slot() {
    let rule = "argument-in-wrong-slot";
    for (before, after) in [
        ("np.zeros(3, 4)", "np.zeros((3, 4))"),
        ("np.full(3, 4, 0)", "np.full((3, 4), 0)"),
        ("np.reshape(a, 2, 3)", "np.reshape(a, (2, 3))"),
        ("np.vstack(a, b)", "np.vstack((a, b))"),
        (
            "np.hstack(a, b, c, dtype=float)",
            "np.hstack((a, b, c), dtype=float)",
        ),
        ("np.stack(a, np.ones(3))", "np.stack((a, np.ones(3)))"),
        ("np.random.rand((3,4))", "np.random.rand(3,4)"),
        ("np.random.random(3,4)", "np.random.random((3,4))"),
        ("np.quantile(a, 95)", "np.percentile(a, 95)"),
        (
            "np.nanquantile(a, q=(.5, 1.2), axis=0)",
            "np.nanpercentile(a, q=(.5, 1.2), axis=0)",
        ),
    ] {
        rewrite(rule, before, after);
    }
    assert!(
        check(rule, "import numpy as np\nnp.linspace(0,1,num=1/n)")[0]
            .fix
            .is_none()
    );
}

#[test]
fn array_construction() {
    let rule = "array-construction";
    for (before, after) in [
        ("np.ones(n) * 0.5", "np.full(n, 0.5, dtype=np.float64)"),
        ("np.asarray(list(range(3)))", "np.arange(3)"),
        ("np.array(n * [True])", "np.full(n, True)"),
        (
            "np.arange(len(x),).astype('i2')",
            "np.arange(len(x), dtype='i2')",
        ),
    ] {
        rewrite(rule, before, after);
    }
    let source = "import numpy as np\nnp.zeros((2,3)).astype(np.float32)\nnp.arange(1/n).astype(float)\ndef f(range): return np.array(range(n))";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 1);
    assert!(
        apply_fixes(source, &diagnostics, false)
            .0
            .contains("np.zeros((2,3), dtype=np.float32)")
    );
}

#[test]
fn array_default_argument() {
    let rule = "array-default-argument";
    rewrite(
        rule,
        "def add_one(acc=np.zeros(2)):\n    acc += 1\n    return acc",
        "def add_one(acc=None):\n    acc = np.zeros(2) if acc is None else acc\n    acc += 1\n    return acc",
    );
    rewrite(
        rule,
        "def f(*, a: T=np.eye(2)):\n    'doc'\n    a.fill(1)",
        "def f(*, a: T=None):\n    'doc'\n    a = np.eye(2) if a is None else a\n    a.fill(1)",
    );
    let source = "import numpy as np
def f(x=np.ones(1)):
    def g(): x.sort()
    return x
def h(y=np.ones(1)):
    y[0] += 1
    y.sort()
";
    assert_eq!(check(rule, source).len(), 1);
}

#[test]
fn array_truth_value() {
    let rule = "array-truth-value";
    for (before, after) in [
        ("x[(x > 2) and (x < 8)]", "x[(x > 2) & (x < 8)]"),
        ("x[x > 2 or x < 8]", "x[(x > 2) | (x < 8)]"),
        ("x[not x > 2]", "x[~(x > 2)]"),
        ("a.x[lo <= a.x < hi]", "a.x[(lo <= a.x) & (a.x < hi)]"),
    ] {
        rewrite(rule, before, after);
    }
    let diagnostics = check(
        rule,
        "import numpy as np\nx[(x > 0) and flag]\nx[x > 2 & x < 8]\nx[1 < y < 3]",
    );
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn assert_on_arrays() {
    let rule = "assert-on-arrays";
    for (args, tol) in [
        ("", "rtol=1e-05, atol=1e-08"),
        (", rtol=r", "rtol=r, atol=1e-08"),
        (", atol=t", "rtol=1e-05, atol=t"),
        (", atol=t, rtol=r", "rtol=r, atol=t"),
        (", r, t", "rtol=r, atol=t"),
        (", r, atol=t", "rtol=r, atol=t"),
    ] {
        rewrite(
            rule,
            &format!("assert np.allclose(a, b{args})"),
            &format!("np.testing.assert_allclose(a, b, {tol}, equal_nan=False)"),
        );
    }
    for expr in ["np.array_equal(a,b)", "(a == b).all()", "np.all(a == b)"] {
        rewrite(
            rule,
            &format!("assert {expr}, 'oops'"),
            "np.testing.assert_array_equal(a, b, err_msg='oops')",
        );
    }
    rewrite(
        rule,
        "assert np.allclose(a,b), 'oops'",
        "np.testing.assert_allclose(a, b, rtol=1e-05, atol=1e-08, equal_nan=False, err_msg='oops')",
    );
    let diagnostics = check(
        rule,
        "import numpy as np\nassert np.allclose(a,b,equal_nan=True)\nassert np.array_equal(a,b), msg",
    );
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn axis_reduce_loop() {
    let rule = "axis-reduce-loop";
    rewrite(
        rule,
        "importance = []\nfor j, name in enumerate(features):\n    importance.append(np.mean(np.abs(shap_values[:, j])))",
        "importance = np.abs(shap_values).mean(axis=0)",
    );
    rewrite(
        rule,
        "[np.nanmean(X[:, j]) for j in range(n)]",
        "np.nanmean(X, axis=0)",
    );
    rewrite(
        rule,
        "[np.corrcoef(X[:, j], y)[0, 1] for j in range(n)]",
        "np.corrcoef(X, y, rowvar=False)[-1, :-1]",
    );
    rewrite(
        rule,
        "for i in range(len(X)):\n    out[i] = np.linalg.norm(X[i] - c)",
        "out[:] = np.linalg.norm(X - c, axis=1)",
    );
    let source = "import numpy as np
[np.sum(X[:, j], axis=1) for j in groups]
[np.mean(X[:, j]) for k in ids]
[j for j in ids if np.sum(X[:, j]) > 0]
";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn builtin_on_array() {
    let rule = "builtin-on-array";
    for (before, after) in [
        ("max(np.abs(signal))", "np.abs(signal).max(axis=0)"),
        ("sum(np.arange(5))", "np.arange(5).sum(axis=0)"),
        ("sum(np.sqrt(a) < 1)", "(np.sqrt(a) < 1).sum(axis=0)"),
        ("min(a > np.log(b))", "(a > np.log(b)).min(axis=0)"),
        ("sorted(np.add(a,b))", "np.sort(np.add(a,b))"),
        ("list(np.exp(a))", "np.exp(a).tolist()"),
    ] {
        rewrite(rule, before, after);
    }
    assert!(
        check(
            rule,
            "import numpy as np\nany(np.log(a))\ndef f(sum): return sum(np.abs(a))"
        )
        .is_empty()
    );
}

#[test]
fn char_module() {
    let rule = "char-module";
    for name in ["upper", "equal", "multiply", "partition"] {
        rewrite(
            rule,
            &format!("np.char.{name}(x)"),
            &format!("np.strings.{name}(x)"),
        );
    }
    let source = "import numpy as np\nnp.char.upper(x)\nnp.char.split(x)\nother.char.upper(x)";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
}

#[test]
fn clock_seed() {
    let rule = "clock-seed";
    for name in ["default_rng", "RandomState", "SeedSequence"] {
        rewrite(
            rule,
            &format!("import time\nrng = np.random.{name}(int(time.time()))"),
            &format!("import time\nrng = np.random.{name}()"),
        );
    }
    let source = "import numpy as np
from datetime import datetime
np.random.seed(int(datetime.now().timestamp()))
np.random.default_rng(42)
def f(datetime): return np.random.default_rng(datetime.now())
";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn compare_reductions() {
    let rule = "compare-reductions";
    rewrite(rule, "a.all() == b.all()", "np.array_equal(a, b)");
    rewrite(rule, "np.any(a) == np.any(b)", "np.array_equal(a, b)");
    assert!(
        check(
            rule,
            "import numpy as np\na.any() == b.all()\nnp.all(a) == b.all()\na.sum() == b.sum()"
        )
        .is_empty()
    );
    let source = "import numpy as xp\nxp.all(x) == xp.all(y)";
    assert_eq!(
        apply_fixes(source, &check(rule, source), true).0,
        "import numpy as xp\nxp.array_equal(x, y)"
    );
}

#[test]
fn compare_to_nan() {
    let rule = "compare-to-nan";
    for (before, after) in [
        ("x == np.nan", "np.isnan(x)"),
        ("np.nan != x", "~np.isnan(x)"),
        ("float('NaN') == y", "np.isnan(y)"),
        ("import math\nx != math.nan", "import math\n~np.isnan(x)"),
        ("np.nan in np.unique(x)", "np.isnan(np.unique(x)).any()"),
        (
            "np.nan not in np.unique(x)",
            "not np.isnan(np.unique(x)).any()",
        ),
    ] {
        rewrite(rule, before, after);
    }
    assert!(check(rule,"import numpy as np\nassert_equal(x == np.nan, False)\nnp.nan in [np.nan]\ndef f(float): return x == float('nan')").is_empty());
    assert!(
        check(
            rule,
            "import numpy as np\nfrom pandas import Series\nx == np.nan"
        )
        .is_empty()
    );
}

#[test]
fn count_nonzero() {
    let rule = "count-nonzero";
    rewrite(
        rule,
        "np.sum(before != after)",
        "np.count_nonzero(before != after)",
    );
    for expr in [
        "np.where(x > 0)[0]",
        "np.nonzero(x > 0)[0]",
        "np.flatnonzero(x > 0)",
        "np.argwhere(x > 0)",
        "x[x > 0]",
    ] {
        rewrite(rule, &format!("len({expr})"), "np.count_nonzero(x > 0)");
    }
    let source = "import numpy as np
np.sum(x > 2) > 0
np.sum(x > 2) > 0 == flag
np.sum(x > 2) > 1
np.sum(x is None)
";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 1);
    assert!(fixed.contains("np.any(x > 2)\n"));
    assert!(
        check(
            rule,
            "import numpy as np\nimport pandas as pd\nlen(x[x > 0])"
        )
        .is_empty()
    );
}

#[test]
fn rewrites_preserve_argument_grouping() {
    rewrite(
        "assert-on-arrays",
        "assert np.allclose(a, b, rtol=(r := tolerance()))",
        "np.testing.assert_allclose(a, b, rtol=(r := tolerance()), atol=1e-08, equal_nan=False)",
    );
    for (rule, code) in [
        ("argument-in-wrong-slot", "np.vstack(a, dtype=float, *more)"),
        ("array-construction", "np.ones(i for i in shape) * 2"),
        (
            "axis-reduce-loop",
            "[np.quantile(X[:, j], q[j]) for j in range(n)]",
        ),
        (
            "axis-reduce-loop",
            "[np.mean(X[:, j]) for j in range(1, n)]",
        ),
    ] {
        let source = format!("import numpy as np\n{code}");
        let diagnostics = check(rule, &source);
        assert!(diagnostics.iter().all(|d| d.fix.is_none()), "{code}");
    }
}

#[test]
fn deprecated_in_numpy_2() {
    let rule = "deprecated-in-numpy-2";
    for (before, after) in [
        ("np.fix(x)", "np.trunc(x)"),
        ("np.maximum(x, y, z)", "np.maximum(x, y, out=z)"),
        (
            "from numpy.core.numeric import ones",
            "from numpy import ones",
        ),
        ("np.core.defchararray", "np.char"),
        (
            "state.random_integers(n * 2)",
            "state.randint(1, (n * 2) + 1)",
        ),
        (
            "np.fft.irfftn(a, s=dims,)",
            "np.fft.irfftn(a, s=dims, axes=range(-len(dims), 0),)",
        ),
        (
            "def f():\n    a = np.zeros(2)\n    a.shape = (2, 1)",
            "def f():\n    a = np.zeros(2)\n    a = a.reshape((2, 1))",
        ),
    ] {
        rewrite(rule, before, after);
    }
    let source = "import numpy as np
np.fix(x, out=y)
if np.__version__ < '2': np.fix(x)
np.core.numeric.normalize_axis_index
from numpy import core as c
np.fft.fftn(x, s=(size(),))
np.timedelta64(-5)
a.astype('>m8')
rng.random_integers(high=n)
np.datetime64('2024-01-01T12:00-0400')";
    let d = check(rule, source);
    assert_eq!(d.len(), 7);
    assert!(d.iter().all(|x| x.fix.is_none()));
}

#[test]
fn dot_on_matrices() {
    let rule = "dot-on-matrices";
    for (before, after) in [
        ("cov = np.dot(X.T, X) / n", "cov = X.T @ X / n"),
        ("np.dot(a+1, b).T", "((a+1) @ b).T"),
        ("a / np.dot(b,c)", "a / (b @ c)"),
        ("np.dot(a,b)[0]", "(a @ b)[0]"),
        ("-np.dot(a,b)", "-(a @ b)"),
        ("np.dot(a,b)**2", "(a @ b)**2"),
    ] {
        rewrite(rule, before, after);
    }
    assert!(
        check(
            rule,
            "import numpy as np\nnp.dot(a,b,out=c)\ndef f(np): return np.dot(a,b)"
        )
        .is_empty()
    );
}

#[test]
fn eig_on_symmetric() {
    let rule = "eig-on-symmetric";
    rewrite(
        rule,
        "values, vectors = np.linalg.eig(np.cov(data, rowvar=False))",
        "values, vectors = np.linalg.eigh(np.cov(data, rowvar=False))",
    );
    for arg in [
        "x.T @ x",
        "x @ x.T",
        "np.dot(x, x.T)",
        "x + x.T",
        "np.corrcoef(x)",
    ] {
        rewrite(
            rule,
            &format!("np.linalg.eigvals({arg})"),
            &format!("np.linalg.eigvalsh({arg})"),
        );
    }
    assert!(
        check(
            rule,
            "import numpy as np\nnp.linalg.eig(a @ b.T)\nnp.linalg.eig(a.T + a)"
        )
        .is_empty()
    );
}

#[test]
fn element_loop() {
    let rule = "element-loop";
    rewrite(
        rule,
        "for i in range(len(a)):  # values\n    out[i] = np.sin((a)[i])",
        "out[:] = np.sin(a)  # values",
    );
    rewrite(
        rule,
        "out = np.empty_like(a)\nfor i in range(len(a)):\n    out[i] = a[i] * 2 + np.sqrt(b[i])",
        "out = a * 2 + np.sqrt(b)",
    );
    let d = check(
        rule,
        "import numpy as np
x=np.zeros(n)
for i in np.arange(n): x[i] = y[i]
for i in np.ndindex(n): x[i] = np.sin(y[i])
for i in range(n): x[i] = x[i-1]
for i in range(n): x[i] = custom(y[i])
for i in np.nditer(a, flags=['external_loop']): pass
while i < n:
    x[i] = y[i]
    i += 1",
    );
    assert_eq!(d.len(), 3);
}

#[test]
fn expm1_log1p() {
    let rule = "expm1-log1p";
    for (before, after) in [
        ("np.log(1 - p)", "np.log1p(-p)"),
        ("np.log(1 - (p * q))", "np.log1p(-(p * q))"),
        ("np.exp(x) - 1.0", "np.expm1(x)"),
        ("1 - np.exp(-x)", "-np.expm1(-x)"),
        ("np.log(x + 1)", "np.log1p(x)"),
    ] {
        rewrite(rule, before, after);
    }
    assert!(
        check(
            rule,
            "import numpy as np\nnp.log(1+np.exp(x))\nnp.log(1-p*2)\nnp.exp(-1) - 1"
        )
        .is_empty()
    );
}

#[test]
fn file_roundtrip() {
    let rule = "file-roundtrip";
    rewrite(
        rule,
        r#"np.savetxt("cache.txt", data)
data = np.loadtxt("cache.txt")"#,
        r#"np.save("cache.npy", data)
data = np.load("cache.npy")"#,
    );
    rewrite(
        rule,
        "a.tofile(p)\nx=np.fromfile(p,dtype=float)",
        r#"np.save(f"{p}.npy", a)
x=np.load(f"{p}.npy")"#,
    );
    let source = "import numpy as np
np.savetxt(f, a)
np.genfromtxt(f, delimiter=',')
np.loadtxt(other)
a.tofile(self.p)
np.fromfile(self.p)";
    let d = check(rule, source);
    assert_eq!(d.len(), 1);
    assert!(d[0].fix.is_none());
}

#[test]
fn growth_in_loop() {
    let rule = "growth-in-loop";
    rewrite(
        rule,
        "out = np.array([])\nfor part in parts:\n    out = np.append(out, part)",
        "out = np.concatenate(parts)",
    );
    let d = check(
        rule,
        "import numpy as np
while ok: out = np.column_stack([out, a])
for x in xs:
    y = np.append(y, y[0])
    z = np.append(z, x)
    use(z)
for row in rows:
    row = np.hstack((row, x))
for x in xs:
    a = np.zeros(2)
    a = np.append(a, x)",
    );
    assert_eq!(d.len(), 1);
}

#[test]
fn int_mask_as_index() {
    let rule = "int-mask-as-index";
    rewrite(rule, "large = y[(y > 15).astype(int)]", "large = y[y > 15]");
    rewrite(
        rule,
        "x[np.isfinite(x).astype(np.uint32)]",
        "x[np.isfinite(x)]",
    );
    rewrite(
        rule,
        "x[((x>0) & (x<3)).astype('int8')]",
        "x[(x>0) & (x<3)]",
    );
    let d = check(
        rule,
        "import numpy as np\n~(x>0).astype(int)\ny[(x>0).astype(int)]\nx[(x>0).astype(float)]",
    );
    assert_eq!(d.len(), 1);
    assert!(d[0].fix.is_none());
}

#[test]
fn inv_then_multiply() {
    let rule = "inv-then-multiply";
    rewrite(
        rule,
        "beta = np.linalg.inv(X.T @ X) @ X.T @ y",
        "beta = np.linalg.solve(X.T @ X, X.T @ y)",
    );
    for e in [
        "np.linalg.inv(a) @ b",
        "np.linalg.inv(a).dot(b)",
        "np.dot(np.linalg.inv(a), b)",
    ] {
        rewrite(rule, e, "np.linalg.solve(a, b)");
    }
    rewrite(
        rule,
        "np.linalg.inv(a) @ b @ (c + d)",
        "np.linalg.solve(a, b @ (c + d))",
    );
    assert!(
        check(
            rule,
            "import numpy as np\na @ np.linalg.inv(b)\nnp.dot(np.linalg.inv(a),b,out=c)"
        )
        .is_empty()
    );
}

#[test]
fn iterator_to_array() {
    let rule = "iterator-to-array";
    for (before, after) in [
        (
            "lengths = np.array(len(word) for word in words)",
            "lengths = np.array([len(word) for word in words])",
        ),
        ("np.mean(d.items())", "np.mean(list(d.items()))"),
        (
            "np.asarray(zip(x,y),dtype=object)",
            "np.asarray(list(zip(x,y)),dtype=object)",
        ),
        (
            "np.array({x for x in y})",
            "np.array(sorted({x for x in y}))",
        ),
        (
            "np.asanyarray(frozenset(xs), int)",
            "np.asanyarray(sorted(frozenset(xs)), int)",
        ),
        (
            "np.sum((x for x in xs),axis=0)",
            "np.sum(list((x for x in xs)),axis=0)",
        ),
    ] {
        rewrite(rule, before, after);
    }
    let d = check(
        rule,
        "import numpy as np\ndef f(map): return np.array(map(x))\ndef g(list): return np.array(iter(x))\nnp.sum({1,2})",
    );
    assert_eq!(d.len(), 1);
    assert!(d[0].fix.is_none());
}

#[test]
fn iterator_to_array_isin_sets() {
    let rule = "iterator-to-array";
    let source = "import numpy as np
from numpy import isin as contains
np.isin(labels, ({4, 6}))
contains(labels, test_elements=frozenset(ids), invert=True)
np.isin(test_elements={i for i in ids}, element=a)
np.isin(a, set(ids))
np.isin(a, [4, 6])
np.isin(a, [{4, 6}])
np.isin({4, 6}, candidates)
np.isin(a, allowed)
np.isin(a, d.keys())
np.isin(*args, test_elements={1})
np.isin(a, {1}, **kwargs)
np.isin(test_elements={1})
np.isin(a, {1}, test_elements={2})
series.isin({1})
def f(set):
    np.isin(a, set(ids))
def g(np):
    np.isin(a, {1})
";
    let diagnostics = check(rule, source);
    let values: Vec<_> = diagnostics.iter().map(|d| &source[d.range]).collect();
    assert_eq!(
        values,
        ["{4, 6}", "frozenset(ids)", "{i for i in ids}", "set(ids)"]
    );
    assert!(diagnostics.iter().all(|d| d.fix.is_none() && d.message == "numpy.isin treats this set as one object. For membership in its elements, pass a sequence instead."));
    assert_eq!(apply_fixes(source, &diagnostics, true).1, 0);
    assert!(
        check(
            rule,
            "from numpy import isin as contains\nfrom other import contains\ncontains(a, {1})"
        )
        .is_empty()
    );
}

#[test]
fn iterator_to_array_isin_set_factory_bindings() {
    let rule = "iterator-to-array";
    for source in [
        "import numpy as np\nfrom builtins import list as candidates\nif False:\n    from builtins import set as candidates\nnp.isin([4, 5, 6], candidates([4, 6]))\n",
        "import numpy as np\nfrom builtins import set as candidates\nif flag:\n    from builtins import list as candidates\nnp.isin(a, candidates(ids))\n",
        "import numpy as np\nimport builtins as b\nif flag:\n    import other as b\nnp.isin(a, b.set(ids))\n",
        "import numpy as np\nif flag:\n    from builtins import list as set\nnp.isin(a, set(ids))\n",
    ] {
        assert!(check(rule, source).is_empty(), "{source}");
    }
    let source = "import numpy as np\nfrom builtins import set as candidates\nimport builtins as b\nnp.isin(a, candidates(ids))\nnp.isin(a, b.frozenset(ids))\nnp.isin(a, set(ids))\n";
    assert_eq!(check(rule, source).len(), 3);
}

#[test]
fn legacy_polynomial() {
    let rule = "legacy-polynomial";
    for (before, after) in [
        (
            "slope, intercept = np.polyfit(x, y, 1)",
            "intercept, slope = np.polynomial.Polynomial.fit(x, y, 1).convert().coef",
        ),
        (
            "np.polyfit(x,y,deg=3)",
            "np.polynomial.Polynomial.fit(x,y,deg=3).convert().coef[::-1]",
        ),
        (
            "np.polyval(a+b, x)",
            "np.polynomial.polynomial.polyval(x, (a+b)[::-1])",
        ),
        (
            "np.polyder(c)",
            "np.polynomial.polynomial.polyder(c[::-1])[::-1]",
        ),
        ("np.poly1d([1,2])", "np.polynomial.Polynomial([1,2][::-1])"),
        ("np.roots(c)", "np.polynomial.polynomial.polyroots(c[::-1])"),
        (
            "np.poly(x)",
            "np.polynomial.polynomial.polyfromroots(x)[::-1]",
        ),
    ] {
        rewrite(rule, before, after);
    }
    let d = check(
        rule,
        "import numpy as np\nnp.polyadd(c,d)\nnp.polyfit(x,y,2,w=w)\nnp.polyint(x,2)",
    );
    assert_eq!(d.len(), 3);
    assert!(d.iter().all(|x| x.fix.is_none()));
}

#[test]
fn legacy_random() {
    let rule = "legacy-random";
    let source = "import numpy as np
np.random.seed(0)
idx = np.random.choice(len(x), 100, replace=False)
a = np.random.rand(2, 3)
b = np.random.randn(5)
c = np.random.randint(1, 4)
d = np.random.sample()";
    let d = check(rule, source);
    assert_eq!(d.len(), 6);
    assert_eq!(
        apply_fixes(source, &d, true).0,
        "import numpy as np
rng = np.random.default_rng(0)
idx = rng.choice(len(x), 100, replace=False)
a = rng.random((2, 3))
b = rng.standard_normal(5)
c = rng.integers(1, 4)
d = rng.random()"
    );
    let d = check(
        rule,
        "import numpy as np
from sklearn import model_selection
from numpy.random import rand as draw, get_state
np.random.RandomState(3)
np.random.set_state(state)
np.random.exponential()
np.random.default_rng()
def f(np): return np.random.rand()",
    );
    assert_eq!(d.len(), 3);
    assert!(d.iter().all(|x| x.fix.is_none()));
}

#[test]
fn legacy_testing_helper() {
    let rule = "legacy-testing-helper";
    for (before, after) in [
        (
            "from numpy.testing import assert_\nassert_(res.success, res.message)",
            "from numpy.testing import assert_\nassert res.success, res.message",
        ),
        ("np.testing.assert_(a == b)", "assert a == b"),
        ("np.testing.assert_(a\n == b)", "assert (a\n == b)"),
        (
            "np.testing.assert_(a, 'part'\n 'two')",
            "assert (a), ('part'\n 'two')",
        ),
    ] {
        rewrite(rule, before, after);
    }
    let d = check(
        rule,
        "import numpy as np
from numpy.testing import assert_raises_regex
with assert_raises_regex(ValueError,'x'): f()
np.testing.assert_raises(TypeError,f)
x=np.testing.assert_(ok)
np.testing.assert_(ok,msg='fail')
def g(assert_): assert_(ok)",
    );
    assert_eq!(d.len(), 2);
    assert!(d.iter().all(|x| x.fix.is_none()));
}

#[test]
fn log_of_det() {
    let rule = "log-of-det";
    rewrite(
        rule,
        "log_det = np.log(np.linalg.det(cov))",
        "log_det = np.linalg.slogdet(cov).logabsdet",
    );
    rewrite(
        rule,
        "np.log(np.abs(np.linalg.det(a)))",
        "np.linalg.slogdet(a).logabsdet",
    );
    assert!(
        check(
            rule,
            "import numpy as np\nnp.log(np.linalg.norm(x))\nnp.log(np.linalg.det(x),out=z)"
        )
        .is_empty()
    );
}

#[test]
fn log_of_product() {
    let rule = "log-of-product";
    rewrite(
        rule,
        "log_likelihood = np.log(np.prod(probabilities))",
        "log_likelihood = np.sum(np.log(probabilities))",
    );
    assert!(check(rule,"import numpy as np\nnp.log(np.prod(x, axis=0))\nnp.log(other.prod(y))\nnp.log(x.prod())").is_empty());
}

#[test]
fn matrix_product_preserves_token_boundaries() {
    rewrite("dot-on-matrices", "np.dot(a, b)and ok", "(a @ b)and ok");
    rewrite("dot-on-matrices", "np.dot(a\n .T, b)", "(a\n .T @ b)");
}

#[test]
fn file_migration_is_atomic() {
    let source = "import numpy as np\nnp.savetxt(p, a)\nx=np.loadtxt(p)\ny=np.genfromtxt(p)";
    let diagnostics = check("file-roundtrip", source);
    assert_eq!(diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert_eq!(fixed.matches("np.load(").count(), 2);
    assert!(check("file-roundtrip", &fixed).is_empty());
}

#[test]
fn logaddexp() {
    let rule = "logaddexp";
    rewrite(
        rule,
        "softplus = np.log(1 + np.exp(z))",
        "softplus = np.logaddexp(0, z)",
    );
    rewrite(rule, "np.log(np.exp(x) + np.exp(y))", "np.logaddexp(x, y)");
    let ds = check(
        rule,
        "import numpy as np
np.log(np.sum(np.exp(f())))
np.exp(x) / np.exp(x).sum()
np.exp(x) / np.sum(np.exp(y))
np.log(np.sum(np.exp(x - x.max())))
def f(np): return np.log1p(np.exp(z))",
    );
    assert_eq!(ds.len(), 2);
    assert!(ds.iter().all(|d| d.fix.is_none()));
}

#[test]
fn manual_covariance() {
    let rule = "manual-covariance";
    let ds = check(
        rule,
        "import numpy as np
def f(x,n,ddof):
    centered = x - x.mean(axis=0)
    cov = (centered.T @ centered) / (n - ddof)
    return centered.T @ centered / (n - 1)
def gram(x,n): return (x.T @ x) / (n - 1)
def g(x,n):
    centered=x-1
    return (centered.T @ centered)/(n-1)",
    );
    assert_eq!(ds.len(), 2);
    assert!(ds.iter().all(|d| d.fix.is_none()));
}

#[test]
fn mask_operator_precedence() {
    let rule = "mask-operator-precedence";
    rewrite(
        rule,
        "inside = x[x > 2 & x < 8]",
        "inside = x[(x > 2) & (x < 8)]",
    );
    rewrite(rule, "a.x==2|b.y>=1", "(a.x == 2) | (b.y >= 1)");
    let ds = check(
        rule,
        "import numpy
x > f() & y < 8
x > (2 & y) < 8
x in y & z == 1
x > 2 & y < 3 | z == 1",
    );
    assert_eq!(ds.len(), 2);
    assert!(ds.iter().all(|d| d.fix.is_none()));
    assert!(check(rule, "import numpy, pandas\nx > 2 & y < 8").is_empty());
}

#[test]
fn mask_per_label() {
    let rule = "mask-per-label";
    rewrite(
        rule,
        "cleared = np.array([np.where(lot_of == lot, weights, 0.0) for lot in range(lots)])",
        "cleared = (lot_of == np.arange(lots)[:, None]) * weights",
    );
    let ds = check(
        rule,
        "import numpy as np
for k in keys:
    a = values[labels == k]
    b = other[labels == k]
np.stack([labels == i for i in keys])
np.array([labels == j for i in keys])",
    );
    assert_eq!(ds.len(), 2);
    assert!(ds.iter().all(|d| d.fix.is_none()));
}

#[test]
fn mergesort_kind() {
    let rule = "mergesort-kind";
    rewrite(
        rule,
        r#"order = np.argsort(scores, kind="mergesort")"#,
        r#"order = np.argsort(scores, kind="stable")"#,
    );
    let src = "import numpy as np
np.sort(a, kind='mergesort')
a.argsort(kind='mergesort')
jax.numpy.sort(a, kind='mergesort')
def f(np): np.sort(a, kind='mergesort')";
    let ds = check(rule, src);
    assert_eq!(ds.len(), 2);
    assert_eq!(apply_fixes(src, &ds, false).1, 1);
    assert_eq!(apply_fixes(src, &ds, true).1, 2);
}

#[test]
fn nan_to_int() {
    let rule = "nan-to-int";
    rewrite(
        rule,
        "counts = np.where(seen, totals, np.nan).astype(int)",
        "counts = np.where(seen, totals, np.nan)",
    );
    rewrite(
        rule,
        "np.array([np.nan]).astype('uint32')",
        "np.array([np.nan])",
    );
    let ds = check(
        rule,
        "import numpy as np
np.full_like(x, np.nan).astype(np.uintp, copy=False)
np.full(x, np.nan).astype(float)
np.full(x, np.nan).astype('uintfoo')
def f(np): return np.array([np.nan]).astype(int)",
    );
    assert_eq!(ds.len(), 1);
    assert!(ds[0].fix.is_none());
}

#[test]
fn needless_copy() {
    let rule = "needless-copy";
    for (before, after) in [
        (
            "flat = np.concatenate([a, b]).flatten()",
            "flat = np.concatenate([a, b]).ravel()",
        ),
        ("np.random.rand(5).flatten()", "np.random.rand(5).ravel()"),
        ("(a + b).copy().astype(int)", "(a + b).astype(int)"),
        ("np.array(x).copy()", "np.array(x)"),
    ] {
        rewrite(rule, before, after);
    }
    assert!(
        check(
            rule,
            "import numpy as np
np.array(x, copy=True).copy()
np.add(a,b,out=x).flatten()
np.asarray(x).flatten()
x.copy().astype(int,copy=False)"
        )
        .is_empty()
    );
}

#[test]
fn nonuniform_central_difference() {
    let rule = "nonuniform-central-difference";
    let ds = check(
        rule,
        "import numpy as np
def slopes(v,grid):
    step = np.diff(v, axis=1) / np.diff(grid)
    central = (h_left * right + h_right * left) / (h_left + h_right)
    return (a*x + b*y)/(b+a)
def blend(): return (a*x + b*y)/(a+b)
def other(np):
    np.diff(x)
    return (a*x + b*y)/(a+b)",
    );
    assert_eq!(ds.len(), 1);
    assert!(ds[0].fix.is_none());
}

#[test]
fn numpy_import_alias() {
    let rule = "numpy-import-alias";
    let src = "import numpy as N\ndef f(x): return N.sqrt(x)";
    let ds = check(rule, src);
    assert_eq!(ds.len(), 1);
    // Module-level alias rename is Unsafe; local alias rename is Safe.
    assert_eq!(apply_fixes(src, &ds, false).1, 0);
    assert_eq!(
        apply_fixes(src, &ds, true).0,
        "import numpy as np\ndef f(x): return np.sqrt(x)"
    );
    let local = "def f(x):\n    import numpy as N\n    return N.sqrt(x)\n";
    let local_ds = check(rule, local);
    assert_eq!(local_ds.len(), 1);
    assert_eq!(
        apply_fixes(local, &local_ds, false).0,
        "def f(x):\n    import numpy as np\n    return np.sqrt(x)\n"
    );
    for s in [
        "import numpy as N\ndef f(np): return N.sqrt(np)",
        "from numpy import *",
        "import numpy as N\n__all__ = ['N']",
    ] {
        let ds = check(rule, s);
        assert_eq!(ds.len(), 1);
        assert!(ds[0].fix.is_none());
    }
    assert!(
        check(
            rule,
            "import numpy as xp\nimport numpy as np\nimport numpy\nfrom .numpy import *"
        )
        .is_empty()
    );
}

#[test]
fn per_value_comprehension() {
    rewrite(
        "per-value-comprehension",
        "r = np.array([np.sqrt(x) for x in a])",
        "r = np.sqrt(np.asarray(a))",
    );
    let rule = "per-value-comprehension";
    for (before, after) in [
        (
            "y = np.array([x*x + 1 for x in a])",
            "y = np.asarray(a)*np.asarray(a) + 1",
        ),
        (
            "np.asarray([x+1 for x in a]).sum()",
            "(np.asarray(a)+1).sum()",
        ),
        (
            "y = np.array([i*2 for i in range(len(a))])",
            "y = np.arange(len(a))*2",
        ),
        (
            "2 * np.array([i+1 for i in range(3)])",
            "2 * (np.arange(3)+1)",
        ),
        ("list(map(np.sqrt, a))", "list(np.sqrt(np.asarray(a)))"),
    ] {
        rewrite(rule, before, after);
    }
    let ds = check(
        rule,
        "import numpy as np
import math
roots = np.array([math.sqrt(x) for x in values])
np.array([x+1 for x in read()])
np.array([i*2 for i in range(f())])
np.array([min(i,2) for i in range(n)])
np.array([x ** i for i in range(n)])
np.array([i + 1 for i in a.shape])
np.array([x+y for x in a for y in b])
np.array([x*x for x in a if x])
map(np.sqrt,[x,y])",
    );
    assert_eq!(ds.len(), 4);
    assert!(ds.iter().all(|d| d.fix.is_none()));
}

#[test]
fn percentile_of_fraction() {
    let rule = "percentile-of-fraction";
    rewrite(
        rule,
        "upper = np.percentile(x, 0.95)",
        "upper = np.quantile(x, 0.95)",
    );
    rewrite(
        rule,
        "np.nanpercentile(x, (.10,.90))",
        "np.nanquantile(x, (.10,.90))",
    );
    assert!(
        check(
            rule,
            "import numpy as np
np.percentile(x,[0.25,99])
np.percentile(x,[0.25,v])
np.percentile(x,0.0)
np.percentile(x,0.5,axis=1)
np.percentile(x,1e-1)"
        )
        .is_empty()
    );
}

#[test]
fn positional_tolerance() {
    let rule = "positional-tolerance";
    rewrite(
        rule,
        "same = np.isclose(a, b, 1e-3)",
        "same = np.isclose(a, b, rtol=1e-3)",
    );
    rewrite(
        rule,
        "np.allclose(a,b,(eps + 1), equal_nan=True)",
        "np.allclose(a,b,rtol=(eps + 1), equal_nan=True)",
    );
    rewrite(
        rule,
        "np.isclose(a,b,t:=eps)",
        "np.isclose(a,b,rtol=(t:=eps))",
    );
    let ds = check(
        rule,
        "import numpy as np
np.isclose(*a,b,t)
np.isclose(a,*b,t,equal_nan=True)
np.isclose(a,b,myRTol)
np.isclose(a,b,t,atol=0)
np.isclose(a,b,t,**opts)
np.isclose(a,b,t,1)",
    );
    assert_eq!(ds.len(), 2);
    assert!(ds.iter().all(|d| d.fix.is_none()));
}

#[test]
fn power_half() {
    let rule = "power-half";
    rewrite(rule, "root = np.power(area, 0.5)", "root = np.sqrt(area)");
    rewrite(rule, "np.power((a,b), .5)", "np.sqrt((a,b))");
    assert!(
        check(
            rule,
            "import numpy as np
np.power(x,0.50)
np.power(x,0.5,out=target)
def f(np): return np.power(x,.5)"
        )
        .is_empty()
    );
}

#[test]
fn printoptions_restore() {
    let rule = "printoptions-restore";
    rewrite(
        rule,
        "saved = np.get_printoptions()
np.set_printoptions(precision=3)
text = repr(table)
np.set_printoptions(**saved)",
        "saved = np.get_printoptions()
with np.printoptions(precision=3):
    text = repr(table)",
    );
    let ds = check(
        rule,
        "import numpy as np
saved = np.get_printoptions()
np.set_printoptions(precision=3)
print(table)
np.set_printoptions(**saved)
np.set_printoptions(**saved, precision=2)
def f(np): np.set_printoptions(**saved)",
    );
    assert_eq!(ds.len(), 1);
    assert!(ds[0].fix.is_none());
}

#[test]
fn randint_single_value() {
    let rule = "randint-single-value";
    for (before, after) in [
        (
            "coin = rng.integers(0, 1, size=10)",
            "coin = rng.integers(0, 2, size=10)",
        ),
        ("np.random.randint(1)", "np.random.randint(0, 2)"),
        (
            "np.random.randint((1), size=n)",
            "np.random.randint(0, 2, size=n)",
        ),
        ("rng.integers(1,size=n)", "rng.integers(0, 2,size=n)"),
    ] {
        rewrite(rule, before, after);
    }
    assert!(
        check(
            rule,
            "import numpy as np
rng.integers(0,1,endpoint=False)
np.random.randint(1,dtype=int)
random.randint(0,1)
def f(np): return np.random.randint(1)"
        )
        .is_empty()
    );
}

#[test]
fn logaddexp_generator_argument() {
    rewrite(
        "logaddexp",
        "np.log1p(np.exp(x for x in items))",
        "np.logaddexp(0, (x for x in items))",
    );
}

#[test]
fn mask_per_label_chained_call() {
    rewrite(
        "mask-per-label",
        "np.array([np.where(labels == i, w, 0) for i in range(n)]).sum()",
        "((labels == np.arange(n)[:, None]) * w).sum()",
    );
}

#[test]
fn audit2_numpy_regressions() {
    // Unimported bare assert_ must not fire when numpy.testing.* is not star-imported.
    assert!(
        check(
            "legacy-testing-helper",
            "import numpy as np\nfrom other_lib import *\nassert_(x)\n"
        )
        .is_empty()
    );

    // Right-nested @ and .dot() inside @ must fire inv-then-multiply.
    let inv_src = "import numpy as np\na = A @ (np.linalg.inv(B) @ C)\nb = A @ np.linalg.inv(B).dot(C)\nc = np.linalg.inv(A).dot(B) @ C\n";
    assert_eq!(check("inv-then-multiply", inv_src).len(), 3);

    // Lambda shadowing range/len must withhold fft fix; ternary orelse __version__ must not suppress np.fix.
    let dep_src = "import numpy as np\nf = lambda range, len: np.fft.fftn(a, s=dims)\ng = np.fix(x) if cond else np.__version__\nh = rng.random_integers(5, None)\n";
    let dep_diags = check("deprecated-in-numpy-2", dep_src);
    assert_eq!(dep_diags.len(), 3);
    assert!(dep_diags[0].fix.is_none());
    assert!(dep_diags[1].fix.is_some());
    assert!(dep_diags[2].fix.is_none());

    // Yield / generator / ternary / BoolOp withhold broken fixes.
    let gen_growth = "import numpy as np\ndef f(xs):\n    out = np.array([])\n    for part in (x for x in xs):\n        out = np.append(out, part)\n    return out\n";
    let g_diags = check("growth-in-loop", gen_growth);
    assert_eq!(g_diags.len(), 1);
    assert!(g_diags[0].fix.is_none());

    let elem_ternary = "import numpy as np\nout = np.zeros_like(a)\nfor i in range(len(a)):\n    out[i] = a[i] if a[i] > 0 else b[i]\n";
    let e_diags = check("element-loop", elem_ternary);
    assert_eq!(e_diags.len(), 1);
    assert!(e_diags[0].fix.is_none());

    // Nested def shadowing rng inside an if branch must withhold legacy-random migration.
    let nested_rng = "import numpy as np\nnp.random.seed(0)\nif flag:\n    def helper(rng):\n        return np.random.normal()\nx = np.random.normal()\n";
    let r_diags = check("legacy-random", nested_rng);
    assert!(r_diags.iter().all(|d| d.fix.is_none()));
}

#[test]
fn random_draw_loop() {
    let rule = "random-draw-loop";
    rewrite(
        rule,
        "errors = []\nfor _ in range(units):\n    base = rng.uniform(20, 60)\n    errors.append(base * grid - cost)",
        "base = rng.uniform(20, 60, size=(units, 1))\nerrors = base * grid - cost",
    );
    assert_eq!(check(rule,"import numpy\nfor _ in range(n): self.rs.choice(xs)\nfor i in range(n): rng.normal()\nfor _ in range(n): x.random()").len(),1);
}

#[test]
fn random_draw_loop_ignores_array_draws() {
    let rule = "random-draw-loop";
    let in_loop = |body: &str| {
        check(
            rule,
            &format!("import numpy as np\nfor _ in range(n): {body}\n"),
        )
    };

    let issue = "import numpy as np\n\n\ndef mean_score(model, years, days):\n    rng = np.random.default_rng(0)\n    total = 0.0\n    for _ in range(years):\n        inputs = rng.standard_normal((days, 4))\n        noise = rng.standard_normal(days)\n        total += model.fit(inputs, noise).score(inputs, noise)\n    return total / years\n";
    assert!(check(rule, issue).is_empty());

    // Each method with its scalar arguments. A size in the next slot makes it an array draw.
    for (method, scalar_args) in [
        ("random", ""),
        ("standard_normal", ""),
        ("choice", "xs, "),
        ("exponential", "2.0, "),
        ("poisson", "2.0, "),
        ("uniform", "0, 1, "),
        ("normal", "0, 1, "),
        ("integers", "0, 5, "),
        ("lognormal", "0, 1, "),
        ("gamma", "2, 1, "),
        ("beta", "2, 1, "),
        ("binomial", "5, 0.5, "),
    ] {
        for (size, hits) in [
            ("", 1),
            ("None", 1),
            ("size=None", 1),
            ("k", 0),
            ("size=k", 0),
        ] {
            let call = format!("rng.{method}({scalar_args}{size})");
            assert_eq!(in_loop(&call).len(), hits, "{call}");
        }
    }

    for array_draw in [
        "rng.random(out=buf)",
        "rng.standard_normal(None, np.float32, buf)",
        "rng.permutation(xs)",
        // Unpacked arguments may carry a size.
        "rng.normal(*args)",
        "rng.normal(0, 1, **kwargs)",
    ] {
        assert!(in_loop(array_draw).is_empty(), "{array_draw}");
    }
    for scalar_draw in [
        "rng.random(out=None)",
        "rng.normal(0, 1, None, **kwargs)",
        "f(rng.normal(size=k), rng.uniform(20, 60))",
    ] {
        assert_eq!(in_loop(scalar_draw).len(), 1, "{scalar_draw}");
    }
}

#[test]
fn read_uninitialized() {
    let rule = "read-uninitialized";
    rewrite(
        rule,
        "total = np.empty(n) + offset",
        "total = np.zeros(n) + offset",
    );
    rewrite(rule, "np.empty_like(x) == y", "np.zeros_like(x) == y");
    assert!(check(rule,"import numpy as xp\nxp.empty((n,0)).item()\nxp.nan * xp.empty(n)\nf(xp.empty(n).sum)\ndef f(xp): return xp.empty(n).sum()").is_empty());
}

#[test]
fn recurrence_loop() {
    let rule = "recurrence-loop";
    rewrite(
        rule,
        "for i in range(1, n):\n    a[i] = a[i-1] + x[i]",
        "a[1:n] = a[0] + np.cumsum(x[1:n])",
    );
    let source = "import numpy as np\nlog_price = np.empty(days + 1)\nlog_price[0] = first\nfor t in range(1, days + 1):\n    log_price[t] = intercept + slope * log_price[t - 1] + sd * rng.standard_normal()";
    let fixed = apply_fixes(source, &check(rule, source), true).0;
    assert!(fixed.contains("import scipy.signal"));
    assert!(fixed.ends_with("shocks = intercept + sd * rng.standard_normal(days)\nlater, _ = scipy.signal.lfilter([1.0], [1.0, -slope], shocks, zi=[slope * first])\nlog_price = np.concatenate([[first], later])"));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn dense_identity_row() {
    let source = "import numpy as np\nfrom numpy import identity as basis\na = np.eye(cuts.shape[1])[-1]\nb = np.eye(len(powers))[0]\nc = np.eye(steps + 1, dtype=np.float32)[+3]\nd = basis(n)[-1]\ne = np.eye(shape.widths[0])[12]\n";
    let diagnostics = check("dense-identity-row", source);
    let expected = [
        "np.eye(cuts.shape[1])[-1]",
        "np.eye(len(powers))[0]",
        "np.eye(steps + 1, dtype=np.float32)[+3]",
        "basis(n)[-1]",
        "np.eye(shape.widths[0])[12]",
    ];
    assert_eq!(diagnostics.len(), expected.len());
    for (diagnostic, expected) in diagnostics.iter().zip(expected) {
        assert_eq!(
            &source[usize::from(diagnostic.range.start())..usize::from(diagnostic.range.end())],
            expected
        );
        assert!(diagnostic.fix.is_none());
        assert_eq!(diagnostic.rule.severity, xpx::registry::Severity::Info);
    }
    let negatives = "import numpy as np\nimport scipy as sp\nfrom numpy import eye as basis\nnp.eye(4)[0]\nnp.eye(n)[True]\nnp.eye(n)[i]\nnp.eye(n)[[0]]\nnp.eye(n)[:]\nnp.eye(n)[0, :]\nnp.eye(n, 2)[0]\nnp.eye(n, k=1)[0]\nnp.eye(n, like=arr)[0]\nnp.eye(n, dtype=float, order='C')[0]\nnp.eye(*args)[0]\nnp.eye(n, **kwargs)[0]\nnp.eye(n)[0] = 1\ndel np.eye(n)[0]\nsp.eye(n)[0]\nnp.linalg.eye(n)[0]\ndef shadow(np, basis):\n    return np.eye(n)[0], basis(n)[0]\n";
    assert!(check("dense-identity-row", negatives).is_empty());
    assert!(
        check(
            "dense-identity-row",
            "import numpy as np\nnp = other\nnp.eye(n)[0]\n"
        )
        .is_empty()
    );
}

#[test]
fn dense_identity_row_subarray_dtype_advice() {
    let source = "import numpy as np\ndt = (np.float64, (2,))\na = np.eye(n, dtype=dt)[0]\nb = np.identity(n, dtype=dt)[0]\n";
    let diagnostics = check("dense-identity-row", source);
    assert_eq!(diagnostics.len(), 2);
    for diagnostic in diagnostics {
        assert_eq!(
            diagnostic.message,
            "This row keeps an entire identity matrix alive. For large widths, consider whether the allocation is necessary."
        );
        assert!(diagnostic.fix.is_none());
    }
}

#[test]
fn reduce_last() {
    let rule = "reduce-last";
    rewrite(
        rule,
        "total = np.cumsum(amounts)[-1]",
        "total = np.sum(amounts)",
    );
    rewrite(rule, "np.cumprod(p)[- 1]", "np.prod(p)");
    assert!(check(rule,"import numpy as np\nnp.cumsum(x, axis=1)[-1]\nnp.cumsum(x)[0]\ndef f(np): return np.cumsum(x)[-1]").is_empty());
}

#[test]
fn result_discarded() {
    let rule = "result-discarded";
    rewrite(
        rule,
        "np.append(lengths, 1)",
        "lengths = np.append(lengths, 1)",
    );
    rewrite(
        rule,
        "self.data.astype(float)",
        "self.data = self.data.astype(float)",
    );
    assert!(check(rule,"import numpy as np\nnp.clip(a,0,1,a)\na.round(2,a)\nwith pytest.raises(TypeError): np.asarray(a)\n# %%\nnp.sort(a)\n# In[2]:\nnp.sort(b)").is_empty());
}

#[test]
fn result_is_none() {
    let rule = "result-is-none";
    for (before, after) in [
        ("values = values.sort()", "values.sort()"),
        ("a = np.add.at(a, idx, 1)", "np.add.at(a, idx, 1)"),
        ("a = np.random.shuffle(a)", "np.random.shuffle(a)"),
        ("x = self.RNG.shuffle(x)", "self.RNG.shuffle(x)"),
        ("x = x.fill(2)", "x.fill(2)"),
    ] {
        rewrite(rule, before, after);
    }
    let diagnostics = check(
        rule,
        "import numpy as xp\nx = xp.sort(x)\nx = cursor.sort('k')\ny = a.sort(-1)\ndef f(): return xp.put(a, i, v)\nz = rng.shuffle(x)",
    );
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn rng_in_loop() {
    let rule = "rng-in-loop";
    rewrite(
        rule,
        "noise = [np.random.default_rng().normal() for _ in range(n)]",
        "rng = np.random.default_rng()\nnoise = rng.normal(size=n)",
    );
    let diagnostics = check(
        rule,
        "import numpy as xp\nfor v in xp.random.default_rng().random(3):\n    while xp.random.default_rng().random(): break\n    def nested(): return xp.random.default_rng()\n[xp.random.default_rng(i) for i in range(3)]",
    );
    assert_eq!(diagnostics.len(), 1);
}

#[test]
fn running_sum_loop() {
    let rule = "running-sum-loop";
    let source = "import numpy as np\ntotal = 0.0\nfor i in range(g.size):\n    total += g[i]\n    left[i] = total\nfor i in range(1, g.shape[1]):\n    if ok: a[:,i] = a[:,i-1] + g[:,i]\nfor i in range(n): total += g[i]\nfor i in range(g.size): total += g[j]";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn same_kind_real_check() {
    let rule = "same-kind-real-check";
    let source = "import numpy as xp\ntry:\n    result = xp.asarray(values).astype(float, casting='same_kind')\nexcept TypeError as exc:\n    raise ValueError('values must be real') from exc\na.astype(dtype=xp.longdouble,casting='same_kind')\na.astype('f4',casting='same_kind')\ndef f(xp, float):\n    a.astype(xp.double, casting='same_kind')\n    a.astype(float, casting='same_kind')";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 3);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn slice_fill_loop() {
    let rule = "slice-fill-loop";
    rewrite(
        rule,
        "offered = np.zeros_like(line)\nfor level, edge in zip(moved, edges, strict=True):\n    offered[level:] = line[edge]",
        "step = np.searchsorted(moved, np.arange(line.size), side=\"right\") - 1\noffered = np.where(step >= 0, line[edges[np.maximum(step, 0)]], 0.0)",
    );
    let diagnostics = check(
        rule,
        "import numpy\nfor i in indices: out[i:] = 1\nfor i in indices: out[i:n] = 2\nfor i in indices: out[i::2] = 3",
    );
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn sliding_window_loop() {
    let rule = "sliding-window-loop";
    let source = "import numpy as np\nfor t in range(lookback, x.size):\n    trailing[t] = np.mean(x[t - lookback : t])\nfor t in range(n):\n    if ok: out[t-1] = x[t-w+1:t+1].mean()\nfor t in range(n): out[j] = np.mean(x[t-w:t])\nfor t in range(n): out[t] = x[t-w:t]";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn stick_breaking_loop() {
    let rule = "stick-breaking-loop";
    let source = "import numpy as np\nremaining = 1.0\nfor i, frac in enumerate(fractions):\n    gaps[i] = remaining * frac\n    remaining -= gaps[i]\nfor i in range(n):\n    if ok: fractions[i] = x[i] / remaining\n    remaining -= x[i]\nfor i in range(n):\n    x[i] = remaining * a[i]\n    other -= x[i]";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn unpackbits_popcount() {
    let rule = "unpackbits-popcount";
    for before in [
        "np.unpackbits(masks.view(np.uint8)).sum()",
        "np.count_nonzero(np.unpackbits(masks))",
        "np.sum(np.unpackbits(masks.view(np.uint8)))",
        "np.unpackbits(masks).sum()",
    ] {
        rewrite(rule, before, "np.bitwise_count(masks).sum()");
    }
    let diagnostics = check(
        rule,
        "import numpy as xp\nxp.unpackbits(a,axis=0).sum()\nxp.sum(xp.unpackbits(a),axis=1)\nxp.count_nonzero(xp.unpackbits(a, count=n))\nxp.unpackbits(a)\ndef f(xp): return xp.unpackbits(a).sum()",
    );
    assert_eq!(diagnostics.len(), 3);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
}

#[test]
fn vecdot() {
    let rule = "vecdot";
    rewrite(
        rule,
        "squared_length = np.sum(points ** 2, axis=-1)",
        "squared_length = np.vecdot(points, points)",
    );
    for before in [
        "np.sum(a * b, -1)",
        "np.sum(a.conj() * b, axis=-1)",
        "np.sum(np.conj(a) * b, -1)",
    ] {
        rewrite(rule, before, "np.vecdot(a, b)");
    }
    rewrite(
        rule,
        "np.sum(np.square(grid), axis=-1)",
        "np.vecdot(grid, grid)",
    );
    assert!(check(rule,"import numpy as xp\nxp.sum(f() ** 2, axis=-1)\nxp.sum(xp.square(f()), axis=-1)\nxp.sum(a**2,-1)\nxp.sum(a*b,axis=0)\nxp.sum(a*2,axis=-1)\ndef f(xp): return xp.sum(a*b,-1)").is_empty());
}

#[test]
fn removed_in_numpy_2_examples_and_rewrites() {
    let rule = "removed-in-numpy-2";
    // Spec example (combines array copy=False, scalar alias, interpolation=, NaN, ComplexWarning).
    let example_before = "import numpy as np
values = np.array(rows, dtype=np.float_, copy=False)
low = np.quantile(values, 0.1, interpolation=\"nearest\")
clean = np.where(values > 0, values, np.NaN)
warning = np.ComplexWarning
";
    let example_after = "import numpy as np
values = np.asarray(rows, dtype=np.float64)
low = np.quantile(values, 0.1, method=\"nearest\")
clean = np.where(values > 0, values, np.nan)
warning = np.exceptions.ComplexWarning
";
    let diags = check(rule, example_before);
    assert_eq!(diags.len(), 5);
    let (fixed, _) = apply_fixes(example_before, &diags, true);
    assert_eq!(fixed, example_after);
    assert!(check(rule, &fixed).is_empty());

    for (before, after) in [
        ("x = np.unicode", "x = str"),
        ("x = np.PZERO", "x = 0.0"),
        ("x = np.NINF", "x = -np.inf"),
        ("x = np.NINF ** 2", "x = (-np.inf) ** 2"),
        ("x = np.NZERO.hex()", "x = (-0.0).hex()"),
        (
            "x = np.DTypePromotionError",
            "x = np.exceptions.DTypePromotionError",
        ),
        ("x = np.lib.RankWarning", "x = np.exceptions.RankWarning"),
        ("x = np.lib.pad(a, 1)", "x = np.pad(a, 1)"),
        ("x = np.lib.function_base.median(a)", "x = np.median(a)"),
        (
            "x = np.testing.utils.assert_equal",
            "x = np.testing.assert_equal",
        ),
        ("x = np.msort(a)", "x = np.sort(a, axis=0)"),
        ("x = np.asscalar(a)", "x = a.item()"),
        ("x = np.asscalar(a + 1)", "x = (a + 1).item()"),
        ("x = np.in1d(a, b)", "x = np.isin(a, b)"),
        ("x = a.ptp()", "x = np.ptp(a)"),
        ("x = a.ptp(axis=0)", "x = np.ptp(a, axis=0)"),
        ("x = a.tostring()", "x = a.tobytes()"),
        ("x = a.tostring(order='F')", "x = a.tobytes(order='F')"),
        ("a.itemset((1, 2), 3.0)", "a[1, 2] = 3.0"),
        ("a.itemset(0, 1, 2, 3.0)", "a[0, 1, 2] = 3.0"),
        ("a.itemset(4, 1.0)", "a.flat[4] = 1.0"),
        ("x = np.reshape(a, newshape=-1)", "x = np.reshape(a, -1)"),
        (
            "x = np.reshape(a, newshape=(-1,), order='F')",
            "x = np.reshape(a, (-1,), order='F')",
        ),
        (
            "x = np.reshape(a, order='C', newshape=(-1,))",
            "x = np.reshape(a, (-1,), order='C')",
        ),
        (
            "x = np.histogram2d(a, b, normed=True)",
            "x = np.histogram2d(a, b, density=True)",
        ),
        (
            "x = np.bincount(a, minlength=None)",
            "x = np.bincount(a, minlength=0)",
        ),
        (
            "x = np.array(a, copy=False, ndmin=2)",
            "x = np.array(a, copy=None, ndmin=2)",
        ),
        ("x = np.dtype(b'<a8')", "x = np.dtype(b'<S8')"),
        (
            "x = np.fromstring(buf, dtype=np.float64, sep='')",
            "x = np.frombuffer(buf, dtype=np.float64)",
        ),
        (
            "x = np.fromstring(buf, np.float64, -1, '')",
            "x = np.frombuffer(buf, np.float64, -1)",
        ),
    ] {
        rewrite(rule, before, after);
    }
}

#[test]
fn removed_in_numpy_2_masked_ptp() {
    let rule = "removed-in-numpy-2";
    let supported = "import numpy as np
from numpy.ma import array as masked
from numpy.ma.core import array as core_array
np.ma.array([1, 2]).ptp()
m = np.ma.masked_array([1, 2])
m = np.ma.array([1, 2])
m.ptp(fill_value=3)
def aliases(v):
    m = masked(v)
    m.ptp(axis=0)
    x = core_array(v, mask=True)
    x.ptp()
np.ptp(m)
np.ma.ptp(m)
";
    assert!(check(rule, supported).is_empty());
    let shadowed_constructor = "from numpy.ma import array as masked
masked = factory
value = masked([1, 2])
value.ptp()
";
    assert_eq!(check(rule, shadowed_constructor).len(), 1);

    let source = "import numpy as np
plain = np.array([1, 2])
plain.ptp(axis=0)
mixed = np.ma.array([1, 2])
mixed = np.array([1, 2])
mixed.ptp()
original = np.ma.array([1, 2])
other = original
other.ptp()
original[0].ptp()
a, b = np.ma.array([1, 2])
a.ptp()
def unknown(value):
    value.ptp()
def shadowed(np):
    np.ma.array([1]).ptp()
";
    let diagnostics = check(rule, source);
    let spans: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| &source[std::ops::Range::<usize>::from(diagnostic.range)])
        .collect();
    assert_eq!(
        spans,
        [
            "plain.ptp(axis=0)",
            "mixed.ptp()",
            "other.ptp()",
            "original[0].ptp()",
            "a.ptp()",
            "value.ptp()",
            "np.ma.array([1]).ptp()"
        ]
    );
    assert!(
        diagnostics[0]
            .fix
            .as_ref()
            .is_some_and(|fix| fix.applicability().is_unsafe())
    );
    assert!(diagnostics.last().unwrap().fix.is_none());
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert!(count > 0);
    assert!(fixed.contains("np.ptp(plain, axis=0)"));
}

#[test]
fn removed_in_numpy_2_imports_and_edge_cases() {
    let rule = "removed-in-numpy-2";

    // np.math.factorial(5) must emit exactly 1 diagnostic (on np.math, not np.math.factorial).
    let math_diags = check(rule, "import numpy as np\nx = np.math.factorial(5)\n");
    assert_eq!(math_diags.len(), 1);
    assert!(math_diags[0].fix.is_none());

    // Mixed from-import moves: numpy.lib and numpy exceptions.
    let mixed_lib = "from numpy.lib import pad, NumpyVersion\n";
    let d1 = check(rule, mixed_lib);
    assert_eq!(d1.len(), 1);
    let (fixed1, count1) = apply_fixes(mixed_lib, &d1, true);
    assert_eq!(count1, 1);
    assert_eq!(
        fixed1,
        "from numpy.lib import NumpyVersion\nfrom numpy import pad\n"
    );
    assert!(check(rule, &fixed1).is_empty());

    let mixed_exc = "from numpy import isin, AxisError as AE\n";
    let d2 = check(rule, mixed_exc);
    assert_eq!(d2.len(), 1);
    let (fixed2, count2) = apply_fixes(mixed_exc, &d2, true);
    assert_eq!(count2, 1);
    assert_eq!(
        fixed2,
        "from numpy import isin\nfrom numpy.exceptions import AxisError as AE\n"
    );
    assert!(check(rule, &fixed2).is_empty());

    // Single-name byte_bounds and submodule from-imports.
    let bb = "from numpy import byte_bounds\n";
    let (fixed_bb, _) = apply_fixes(bb, &check(rule, bb), true);
    assert_eq!(fixed_bb, "from numpy.lib.array_utils import byte_bounds\n");

    let submod = "from numpy.lib.function_base import median\n";
    let (fixed_sub, _) = apply_fixes(submod, &check(rule, submod), true);
    assert_eq!(fixed_sub, "from numpy import median\n");

    // Diagnostic-only cases: itemset with variable index, core.umath_tests, ERR_* constant, unparenthesized generator msort.
    let diag_only = "import numpy as np
a.itemset(idx, 1.0)
x = np.core.umath_tests
y = np.ERR_IGNORE
z = np.msort(v for v in items)
";
    let d3 = check(rule, diag_only);
    assert_eq!(d3.len(), 4);
    assert!(d3.iter().all(|d| d.fix.is_none()));

    // Suppressions: compat-code, copy-test, assignment target, non-binary fromstring, shadowed np.
    let clean = "import numpy as np
np.float_ = np.float64
parsed = np.fromstring('1 2', sep=' ')
def shadowed(np):
    return np.float_
def compat():
    if np.__version__ < '2':
        return np.int
    return int
def tests_copy(x):
    a = np.array(x, copy=True)
    b = np.array(x, copy=False)
    return a, b
";
    assert!(check(rule, clean).is_empty());
}

#[test]
fn weighted_quantile_method() {
    let rule = "weighted-quantile-method";
    rewrite(
        rule,
        "cut = np.quantile(losses, 0.95, weights=probabilities)",
        "cut = np.quantile(losses, 0.95, weights=probabilities, method=\"inverted_cdf\")",
    );
    rewrite(
        rule,
        "np.percentile(x, 90, method=\"averaged_inverted_cdf\", weights=w)",
        "np.percentile(x, 90, method=\"inverted_cdf\", weights=w)",
    );
    rewrite(
        rule,
        "np.nanpercentile(x, 50, axis=0, weights=w)",
        "np.nanpercentile(x, 50, axis=0, weights=w, method=\"inverted_cdf\")",
    );
    let clean = "import numpy as np
np.quantile(x, 0.5, weights=w, method=\"inverted_cdf\")
np.percentile(x, 90, method='inverted_cdf', weights=w)
np.quantile(x, 0.5, weights=w, method=method_var)
np.quantile(x, 0.5, weights=w, interpolation='linear')
np.quantile(x, 0.5, None, None, False, 'inverted_cdf', weights=w)
np.quantile(x, 0.5, weights=w, **opts)
np.quantile(*args, weights=w)
def f(np):
    return np.quantile(x, 0.5, weights=w)
";
    assert!(check(rule, clean).is_empty());
}

#[test]
fn where_tuple_length() {
    let rule = "where-tuple-length";
    rewrite(
        rule,
        "matches = len(np.where(z > 0))",
        "matches = np.count_nonzero(z > 0)",
    );
    rewrite(
        rule,
        "matches = len(np.nonzero(z))",
        "matches = np.count_nonzero(z)",
    );
    rewrite(
        rule,
        "found = 'yes' if np.where(z > 9) else 'no'",
        "found = 'yes' if np.any(z > 9) else 'no'",
    );
    rewrite(
        rule,
        "if np.nonzero(z > 9):\n    pass",
        "if np.any(z > 9):\n    pass",
    );
    rewrite(
        rule,
        "if flag:\n    pass\nelif np.where(z > 9):\n    pass",
        "if flag:\n    pass\nelif np.any(z > 9):\n    pass",
    );
    rewrite(
        rule,
        "while np.where(z > 0):\n    break",
        "while np.any(z > 0):\n    break",
    );
    rewrite(
        rule,
        "empty = not np.where(z > 0)",
        "empty = not np.any(z > 0)",
    );
    rewrite(
        rule,
        "both = flag and np.nonzero(z)",
        "both = flag and np.any(z)",
    );
    let clean = "import numpy as np
len(np.where(z > 0, z, 0))
len(np.where(z > 0)[0])
x = np.where(z > 0) if cond else y
np.where(z > 9)[0].size > 0
def f(len, np):
    return len(np.where(z > 0))
";
    assert!(check(rule, clean).is_empty());
}

#[test]
fn write_to_copy() {
    let rule = "write-to-copy";
    rewrite(rule, "x.astype(int)[0] = 9", "x[0] = 9");
    rewrite(rule, "x.copy()[1] += 2", "x[1] += 2");
    let diag_only = "import numpy as np
x[x > 2][0] = -1
x[[0, 1]][0] = -1
x[[i for i in range(2)]][0] = -1
x[~mask][0] = -1
x[(x > 1) & (x < 4)][:] = 0
x[np.isfinite(x)][0] += 1
x[a.argsort()][0] = 1
m.flatten()[0] = 1
";
    let diags = check(rule, diag_only);
    assert_eq!(diags.len(), 8);
    assert!(diags.iter().all(|d| d.fix.is_none()));

    let clean = "import numpy as np
grid[i ^ 1][1] += 1
x[1:4][0] = 9
m[0][m[0] > 1] = 0
x[np.flatnonzero(x > 2)[0]] = -1
m.ravel()[0] = 4
df[df['a'] > 0]['b'] = 1
y = x[x > 2][0]
np.copy(x)[0] = 1
";
    assert!(check(rule, clean).is_empty());
}

#[test]
fn audit4b_numpy_fix_safety_regressions() {
    // 1. case np.int: must not rewrite to capture pattern case int:
    let match_src = "import numpy as np\nmatch x:\n    case np.int:\n        pass\n";
    let m_diags = check("removed-in-numpy-2", match_src);
    assert_eq!(m_diags.len(), 1);
    assert!(m_diags[0].fix.is_none());

    // 2. Parenthesized receivers must stay balanced.
    rewrite("removed-in-numpy-2", "(np).lib.pad(a, 1)", "(np).pad(a, 1)");
    let paren_copy = "import numpy as np\n(x.copy)()[0] = 1\n";
    let pc_diags = check("write-to-copy", paren_copy);
    assert_eq!(pc_diags.len(), 1);
    assert!(pc_diags[0].fix.is_none());

    // 3. Token boundaries on return(np).int and return(np).asscalar(a).
    rewrite(
        "removed-in-numpy-2",
        "def f(a):\n    return(np).int",
        "def f(a):\n    return int",
    );
    rewrite(
        "removed-in-numpy-2",
        "def f(a):\n    return(np).asscalar(a)",
        "def f(a):\n    return a.item()",
    );

    // 4. Parenthesized itemset expression statement and generator ptp argument.
    rewrite("removed-in-numpy-2", "(a.itemset(4, v))", "a.flat[4] = v");
    rewrite(
        "removed-in-numpy-2",
        "a.ptp(x for x in axes)",
        "np.ptp(a, (x for x in axes))",
    );
}

#[test]
fn audit4_numpy_b4_regressions() {
    // 1. Multiline / commented dotted name in result-discarded withholds fix.
    let multiline = "import numpy as np\nnp.sort(\n    self # keep\n    .data\n)\n";
    let d1 = check("result-discarded", multiline);
    assert_eq!(d1.len(), 1);
    assert!(d1[0].fix.is_none());

    // 2. Starred args rejected by one_arg; nested walrus rejected by vecdot; named expr rejected in random_draw_loop.
    assert!(check("reduce-last", "import numpy as np\nnp.cumsum(*args)[-1]\n").is_empty());
    let d_unpack = check(
        "unpackbits-popcount",
        "import numpy as np\nnp.unpackbits(*args).sum()\n",
    );
    assert_eq!(d_unpack.len(), 1);
    assert!(d_unpack[0].fix.is_none());
    let d_vec = check(
        "vecdot",
        "import numpy as np\nnp.sum(((y := arr) + 1) ** 2, axis=-1)\n",
    );
    assert_eq!(d_vec.len(), 1);
    assert!(d_vec[0].fix.is_none());

    // 3. recurrence-loop still fixes when import scipy.signal is already present.
    let rec_src = "import numpy as np\nimport scipy.signal\nlog_price = np.empty(days + 1)\nlog_price[0] = first\nfor t in range(1, days + 1):\n    log_price[t] = intercept + slope * log_price[t - 1] + sd * rng.standard_normal()\n";
    let d_rec = check("recurrence-loop", rec_src);
    assert_eq!(d_rec.len(), 1);
    assert!(d_rec[0].fix.is_some());
}

#[test]
fn council_numpy_regressions() {
    // 1. `return(np.zeros(2)).astype(int)` inserts leading space instead of `returnnp.zeros`.
    let ret_src = "import numpy as np\ndef f():\n    return(np.zeros(2)).astype(int)\n";
    let d_ret = check("array-construction", ret_src);
    assert_eq!(d_ret.len(), 1);
    assert_eq!(
        apply_fixes(ret_src, &d_ret, false).0,
        "import numpy as np\ndef f():\n    return np.zeros(2, dtype=int)\n"
    );

    // 2. `case np.NINF:` withholds Safe fix (negated dotted name is SyntaxError in match pattern).
    let match_src = "import numpy as np\nmatch x:\n    case np.NINF:\n        pass\n";
    let d_match = check("removed-in-numpy-2", match_src);
    assert_eq!(d_match.len(), 1);
    assert!(d_match[0].fix.is_none());
}

#[test]
fn triangular_ones_positives() {
    let rule = "triangular-ones";

    let positive = "\
import numpy as np

def triangle(items):
    n = len(items)
    return np.tril(np.ones((n, n)))

constant = np.tril(np.ones((32, 32)))
";
    let diags = check(rule, positive);
    assert_eq!(diags.len(), 2);
    assert_eq!(
        &positive[usize::from(diags[0].range.start())..usize::from(diags[0].range.end())],
        "np.tril(np.ones((n, n)))"
    );
    assert_eq!(
        diags[0].message,
        "Use `np.tri(n)` to build the lower triangle without first allocating a square of ones."
    );
    assert!(diags[0].fix.is_none());
    assert_eq!(diags[0].rule.severity, xpx::registry::Severity::Info);
    assert_eq!(
        &positive[usize::from(diags[1].range.start())..usize::from(diags[1].range.end())],
        "np.tril(np.ones((32, 32)))"
    );
    assert_eq!(
        diags[1].message,
        "Use `np.tri(32)` to build the lower triangle without first allocating a square of ones."
    );
    assert!(diags[1].fix.is_none());

    // Exact span excludes `.T`, indexing, and surrounding arithmetic; preserves alias & value match.
    let span_and_alias = "\
import numpy as nmp
import builtins

def f(items):
    n: int = builtins.len(items)
    a = nmp.tril(nmp.ones((n, n))).T
    b = nmp.tril(nmp.ones((0, 0)))[0]
    c = nmp.tril(nmp.ones((0x10, 16))) / 2
    d = nmp.tril(nmp.ones((16383, 16383)))
    return a, b, c, d

def unrelated_shadow(len):
    return len(1)
";
    let alias_diags = check(rule, span_and_alias);
    assert_eq!(alias_diags.len(), 4);
    assert_eq!(
        &span_and_alias
            [usize::from(alias_diags[0].range.start())..usize::from(alias_diags[0].range.end())],
        "nmp.tril(nmp.ones((n, n)))"
    );
    assert_eq!(
        alias_diags[0].message,
        "Use `nmp.tri(n)` to build the lower triangle without first allocating a square of ones."
    );
    assert_eq!(
        &span_and_alias
            [usize::from(alias_diags[1].range.start())..usize::from(alias_diags[1].range.end())],
        "nmp.tril(nmp.ones((0, 0)))"
    );
    assert_eq!(
        &span_and_alias
            [usize::from(alias_diags[2].range.start())..usize::from(alias_diags[2].range.end())],
        "nmp.tril(nmp.ones((0x10, 16)))"
    );
    assert_eq!(
        alias_diags[2].message,
        "Use `nmp.tri(0x10)` to build the lower triangle without first allocating a square of ones."
    );
    assert_eq!(
        alias_diags[3].message,
        "Use `nmp.tri(16383)` to build the lower triangle without first allocating a square of ones."
    );

    // Silence after recommendation, when disabled, and without numpy import.
    assert!(
        check(
            rule,
            "import numpy as np\ndef f(items):\n    n = len(items)\n    return np.tri(n)\nconstant = np.tri(32)\n"
        )
        .is_empty()
    );
    let disabled = RuleSet::from_selectors(&[], &["numpy/triangular-ones".into()]).unwrap();
    let res = xpx::check_source(positive, Path::new("example.py"), &disabled);
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.rule.id != "numpy/triangular-ones")
    );
    assert!(check(rule, "x = np.tril(np.ones((4, 4)))\n").is_empty());
}

#[test]
fn triangular_ones_boundaries() {
    let rule = "triangular-ones";
    let boundaries = "\
import numpy as np
class Sub(np.ndarray):
    def __array_function__(self, func, types, args, kwargs):
        return None
class FakeModule:
    def ones(self, shape): return shape
    def tril(self, arr): return arr
class FakeSub(FakeModule):
    def ones(self, shape): return [shape]
class StatefulIndex:
    def __init__(self): self.i = 0
    def __index__(self):
        self.i += 1
        return self.i
def f(items, n, m, a, dtype, cond):
    np.tril(np.ones((2, 3)))
    np.tril(np.ones((2, 2, 2)))
    np.tril(np.ones((-1, -1)))
    np.tril(np.ones((True, True)))
    np.tril(np.ones((False, False)))
    np.tril(np.ones((2., 2.)))
    np.tril(np.ones((16384, 16384)))
    np.tril(np.ones((n, m)))
    np.tril(np.ones((a(), a())))
    np.tril(np.ones((n, n)))
    sz = a.size
    np.tril(np.ones((sz, sz)))
    s = StatefulIndex()
    np.tril(np.ones((s, s)))
    np.triu(np.ones((4, 4)))
    np.tril(np.ones((4, 4)), k=0)
    np.tril(np.ones((4, 4)), 0)
    np.tril(np.ones((4, 4), dtype=float))
    np.tril(np.ones((4, 4), dtype=object))
    np.tril(np.ones((4, 4), dtype='U4'))
    np.tril(np.ones((4, 4), order='C'))
    np.tril(np.ones((4, 4), like=Sub((1,))))
    np.tril(np.ones((*a,)))
    np.tril(np.ones([4, 4]))
    np.tril(m=np.ones((4, 4)))
    np.tril(np.ones(shape=(4, 4)))
    fm = FakeSub()
    fm.tril(fm.ones((4, 4)))
    np.tril(fm.ones((4, 4)))
    if cond:
        c = len(items)
    np.tril(np.ones((c, c)))
    r = len(items)
    r = 4
    np.tril(np.ones((r, r)))
    k = len(*items)
    np.tril(np.ones((k, k)))
";
    assert!(check(rule, boundaries).is_empty());

    let scoped_negatives: &[(&str, &str)] = &[
        (
            "module_level_name",
            "import numpy as np\nn = len([1, 2])\nx = np.tril(np.ones((n, n)))\n",
        ),
        (
            "different_module_bindings",
            "import numpy as np\nimport numpy as np2\nx = np.tril(np2.ones((4, 4)))\n",
        ),
        (
            "from_import_direct",
            "from numpy import tril, ones\nx = tril(ones((4, 4)))\n",
        ),
        (
            "relative_import",
            "import numpy\nfrom . import numpy as np\nx = np.tril(np.ones((4, 4)))\n",
        ),
        (
            "nonlocal_write",
            "import numpy as np\ndef f(items):\n    n = len(items)\n    def mutate():\n        nonlocal n\n        n = 4\n    mutate()\n    return np.tril(np.ones((n, n)))\n",
        ),
        (
            "global_local_dim",
            "import numpy as np\ndef f(items):\n    global n\n    n = len(items)\n    return np.tril(np.ones((n, n)))\n",
        ),
        (
            "externally_rebound_len",
            "import numpy as np\ndef f(items):\n    n = len(items)\n    return np.tril(np.ones((n, n)))\ndef hijack():\n    global len\n    len = lambda _: -1\n",
        ),
        (
            "competing_len_import",
            "import numpy as np\nfrom builtins import len\nif flag:\n    from custom import len\ndef f(items):\n    n = len(items)\n    return np.tril(np.ones((n, n)))\n",
        ),
    ];
    for (label, src) in scoped_negatives {
        let hits = check(rule, src);
        assert!(hits.is_empty(), "unexpected hit in `{label}`: {hits:?}");
    }
}

#[test]
fn triangular_ones_controls() {
    let rule = "triangular-ones";
    let control_modules: &[(&str, &str)] = &[
        (
            "wildcard",
            "import numpy as np\nfrom m import *\ndef f():\n    return np.tril(np.ones((4, 4)))\n",
        ),
        (
            "rebound",
            "import numpy as np\nclass User:\n    def tril(self, v): return v\n    def ones(self, v): return v\ndef f():\n    return np.tril(np.ones((4, 4)))\nnp = User()\n",
        ),
        (
            "global_writer",
            "import numpy as np\nclass User:\n    def tril(self, v): return v\n    def ones(self, v): return v\ndef f():\n    return np.tril(np.ones((4, 4)))\ndef change():\n    global np\n    np = User()\n",
        ),
        (
            "local_shadow",
            "import numpy as np\ndef f(np):\n    return np.tril(np.ones((4, 4)))\n",
        ),
        (
            "mixed_import",
            "import numpy as np\nif flag:\n    import other as np\ndef f():\n    return np.tril(np.ones((4, 4)))\n",
        ),
        (
            "stdlib_and_user_types",
            "\
import numpy as np
class Base(np.ndarray):
    def fill(self, v): self[:] = 1
    def copy(self): return 'local'
class Child(Base):
    def fill(self, v): self[:] = 42
    def copy(self): return None
class Proxy:
    def __getattr__(self, key): return lambda *args: key
class Conditional:
    @property
    def tril(self): raise AttributeError
class User:
    def tril(self, v): return v
    def ones(self, v): return v
s = {1} | {2}
f = frozenset({1}) & {1}
ok = 0 == bits & 1 == 0
d = {1: 2}.copy()
np.tril(User().ones((3, 3)))
u = User()
u.tril(u.ones((3, 3)))
b = Child((3,))
b.fill(np.nan)
b.copy()
Proxy().tril(Proxy().ones((3, 3)))
Conditional().tril(np.ones((3, 3)))
",
        ),
        (
            "shadowed_builtins",
            "import numpy as np\ndef f(len, float):\n    n = len([1, 2])\n    return np.tril(np.ones((n, n)))\n",
        ),
        (
            "class_conditional_import_fallback",
            "\
class Base:
    def ones(self, shape): return shape
    def tril(self, value): return value
class Child(Base):
    def ones(self, shape): return 'child'
np = Child()
use_numpy = False
class C:
    if use_numpy:
        import numpy as np
    result = np.tril(np.ones((3, 3)))
",
        ),
    ];
    for (label, src) in control_modules {
        let hits = check(rule, src);
        assert!(hits.is_empty(), "unexpected hit in `{label}`: {hits:?}");
    }
}

#[test]
fn linalg_matrix_diagonal_trace_positives() {
    let rule = "linalg-matrix-diagonal-trace";

    let positive = "\
import numpy as np

def matrices():
    x = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)
    diagonal = np.diagonal(x, axis1=-2, axis2=-1)
    y = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)
    trace = np.trace(y, offset=1, axis1=-2, axis2=-1)
    return diagonal, trace
";
    let diags = check(rule, positive);
    assert_eq!(diags.len(), 2);
    assert_eq!(
        &positive[usize::from(diags[0].range.start())..usize::from(diags[0].range.end())],
        "np.diagonal(x, axis1=-2, axis2=-1)"
    );
    assert_eq!(
        diags[0].message,
        "On NumPy 2.0+, use `np.linalg.diagonal(x)` for the last two axes."
    );
    assert!(diags[0].fix.is_none());
    assert_eq!(diags[0].rule.severity, xpx::registry::Severity::Info);
    assert_eq!(
        &positive[usize::from(diags[1].range.start())..usize::from(diags[1].range.end())],
        "np.trace(y, offset=1, axis1=-2, axis2=-1)"
    );
    assert_eq!(
        diags[1].message,
        "On NumPy 2.0+, use `np.linalg.trace(y, offset=1)` for the last two axes."
    );
    assert!(diags[1].fix.is_none());

    // Exact span excludes surrounding np.sqrt/indexing, preserves alias, keyword order, and explicit offset.
    let nested_and_alias = "\
import numpy as nmp

def correlation_from_covariance(covariance):
    matrices = nmp.asarray(covariance, dtype=nmp.float64)
    scale = nmp.sqrt(nmp.diagonal(matrices, axis1=-2, axis2=-1))
    return scale

def offsets(data):
    a: object = nmp.asarray(data, dtype=nmp.float64)
    r0 = nmp.diagonal(a, axis2=-1, offset=0, axis1=-2)[0]
    b = nmp.asarray(data, dtype=nmp.float64)
    r1 = nmp.trace(b, offset=-32767, axis1=-2, axis2=-1)
    c = nmp.asarray(data, dtype=nmp.float64)
    r2 = nmp.trace(c, axis1=-2, axis2=-1, offset=32767)
    return r0, r1, r2

def unrelated_shadow(float):
    return float(1)

class Calc:
    def method(self, data):
        arr = nmp.asarray(data, dtype=nmp.float64)
        return nmp.diagonal(arr, axis1=-2, axis2=-1)
";
    let alias_diags = check(rule, nested_and_alias);
    assert_eq!(alias_diags.len(), 5);
    assert_eq!(
        &nested_and_alias
            [usize::from(alias_diags[0].range.start())..usize::from(alias_diags[0].range.end())],
        "nmp.diagonal(matrices, axis1=-2, axis2=-1)"
    );
    assert_eq!(
        alias_diags[0].message,
        "On NumPy 2.0+, use `nmp.linalg.diagonal(matrices)` for the last two axes."
    );
    assert_eq!(
        &nested_and_alias
            [usize::from(alias_diags[1].range.start())..usize::from(alias_diags[1].range.end())],
        "nmp.diagonal(a, axis2=-1, offset=0, axis1=-2)"
    );
    assert_eq!(
        alias_diags[1].message,
        "On NumPy 2.0+, use `nmp.linalg.diagonal(a, offset=0)` for the last two axes."
    );
    assert_eq!(
        alias_diags[2].message,
        "On NumPy 2.0+, use `nmp.linalg.trace(b, offset=-32767)` for the last two axes."
    );
    assert_eq!(
        alias_diags[3].message,
        "On NumPy 2.0+, use `nmp.linalg.trace(c, offset=32767)` for the last two axes."
    );
    assert_eq!(
        alias_diags[4].message,
        "On NumPy 2.0+, use `nmp.linalg.diagonal(arr)` for the last two axes."
    );

    // Silence after recommendation, when disabled, and without numpy import.
    assert!(
        check(
            rule,
            "import numpy as np\ndef f(data):\n    x = np.asarray(data, dtype=np.float64)\n    return np.linalg.diagonal(x), np.linalg.trace(x, offset=1)\n"
        )
        .is_empty()
    );
    let disabled =
        RuleSet::from_selectors(&[], &["numpy/linalg-matrix-diagonal-trace".into()]).unwrap();
    let res = xpx::check_source(positive, Path::new("example.py"), &disabled);
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.rule.id != "numpy/linalg-matrix-diagonal-trace")
    );
    assert!(
        check(
            rule,
            "def f(data):\n    x = np.asarray(data, dtype=np.float64)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n"
        )
        .is_empty()
    );
}

#[test]
fn linalg_matrix_diagonal_trace_signature_boundaries() {
    let rule = "linalg-matrix-diagonal-trace";
    let boundaries = "\
import numpy as np
class Sub(np.ndarray):
    def __array_function__(self, func, types, args, kwargs):
        return func.__name__, func.__module__
class Proxy:
    def __getattr__(self, key):
        raise AssertionError(key)
class Unavailable:
    def __get__(self, instance, owner):
        raise AttributeError
class WithDescriptor:
    trace = Unavailable()
    diagonal = Unavailable()
def f(data, k, buf, custom_dt, kw, args, sub_param: np.ndarray):
    a = np.asarray(data, dtype=np.float64)
    np.diagonal(a, axis1=-1, axis2=-2)
    b = np.asarray(data, dtype=np.float64)
    np.diagonal(b, axis1=1, axis2=2)
    c = np.asarray(data, dtype=np.float64)
    np.diagonal(c, 1, axis1=-2, axis2=-1)
    d = np.asarray(data, dtype=np.float64)
    np.trace(d, axis1=-2, axis2=-1, out=buf)
    e = np.asarray(data, dtype=np.float64)
    np.trace(e, axis1=-2, axis2=-1, dtype=np.float64)
    g = np.asarray(data, dtype=np.float64)
    np.diagonal(a=g, axis1=-2, axis2=-1)
    h = np.asarray(data, dtype=np.float64)
    np.trace(h, offset=k, axis1=-2, axis2=-1)
    i = np.asarray(data, dtype=np.float64)
    np.trace(i, offset=1 + 0, axis1=-2, axis2=-1)
    j = np.asarray(data, dtype=np.float64)
    np.trace(j, offset=True, axis1=-2, axis2=-1)
    l = np.asarray(data, dtype=np.float64)
    np.trace(l, offset=False, axis1=-2, axis2=-1)
    m = np.asarray(data, dtype=np.float64)
    np.trace(m, offset=1.0, axis1=-2, axis2=-1)
    n = np.asarray(data, dtype=np.float64)
    np.trace(n, offset=32768, axis1=-2, axis2=-1)
    o = np.asarray(data, dtype=np.float64)
    np.trace(o, offset=-32768, axis1=-2, axis2=-1)
    p = np.asarray(data, dtype=np.float64)
    np.trace(p, offset=+1, axis1=-2, axis2=-1)
    q = np.asarray(data, dtype=np.float64)
    np.trace(q, offset=--1, axis1=-2, axis2=-1)
    r = np.asarray(data, dtype=np.float64)
    r.trace(axis1=-2, axis2=-1)
    s = np.asarray(data, dtype=np.float64)
    np.diagonal(s, axis1=-2, axis2=-1, unknown=1)
    t = np.asarray(data, dtype=np.float64)
    np.diagonal(t, axis1=-2, axis2=-1, **kw)
    u = np.asarray(data, dtype=np.float64)
    np.diagonal(*args, axis1=-2, axis2=-1)
    v = np.asarray(data, dtype=np.float64)
    np.diagonal(v, axis1=-2, axis2=-1, axis1=-2)
    w = np.asarray(data, dtype=float)
    np.diagonal(w, axis1=-2, axis2=-1)
    z1 = np.asarray(data, dtype=object)
    np.diagonal(z1, axis1=-2, axis2=-1)
    z2 = np.asarray(data, dtype=custom_dt)
    np.diagonal(z2, axis1=-2, axis2=-1)
    z3 = np.asarray(data, dtype='float64')
    np.diagonal(z3, axis1=-2, axis2=-1)
    z4 = np.asarray(data, dtype=np.float64, like=sub_param)
    np.diagonal(z4, axis1=-2, axis2=-1)
    z5 = np.asarray(data, dtype=np.float64, copy=False)
    np.diagonal(z5, axis1=-2, axis2=-1)
    z6 = np.asarray(data, np.float64)
    np.diagonal(z6, axis1=-2, axis2=-1)
    z7 = np.asarray(*args, dtype=np.float64)
    np.diagonal(z7, axis1=-2, axis2=-1)
    z8 = np.asarray(data, dtype=np.float64).view(Sub)
    np.diagonal(z8, axis1=-2, axis2=-1)
    z9 = np.asanyarray(data, dtype=np.float64)
    np.diagonal(z9, axis1=-2, axis2=-1)
    z10 = np.array(data, dtype=np.float64)
    np.diagonal(z10, axis1=-2, axis2=-1)
    z11 = np.zeros((2, 2), dtype=np.float64)
    np.diagonal(z11, axis1=-2, axis2=-1)
    np.diagonal(sub_param, axis1=-2, axis2=-1)
    np.diagonal(Proxy(), axis1=-2, axis2=-1)
    np.trace(WithDescriptor(), axis1=-2, axis2=-1)
    z22 = np.asarray(data, dtype=np.float64)
    return np.trace(z22, offset=- # comment
        1, axis1=-2, axis2=-1)
";
    assert!(check(rule, boundaries).is_empty());
}

#[test]
fn linalg_matrix_diagonal_trace_origin_boundaries() {
    let rule = "linalg-matrix-diagonal-trace";
    let flow_and_compat = "\
import numpy as np
def f(data, buf, cond, other):
    z12 = np.asarray(data, dtype=np.float64)
    z12[0] = 0.0
    np.diagonal(z12, axis1=-2, axis2=-1)
    z13 = z14 = np.asarray(data, dtype=np.float64)
    np.diagonal(z13, axis1=-2, axis2=-1)
    z15 = np.asarray(data, dtype=np.float64)
    res1 = (buf(z15), np.diagonal(z15, axis1=-2, axis2=-1))
    z16 = np.asarray(data, dtype=np.float64)
    res2 = np.diagonal(z16, axis1=-2, axis2=-1) if buf(z16) else None
    z16b = np.asarray(data, dtype=np.float64)
    res2b = dict(value=np.trace(z16b, axis1=-2, axis2=-1), *buf(z16b))
    z16c = np.asarray(data, dtype=np.float64)
    res2c = dict(value=np.trace(z16c, axis1=-2, axis2=-1), **buf(z16c))
    z17 = np.asarray(data, dtype=np.float64)
    z17[0] = np.trace(z17, axis1=-2, axis2=-1)
    z18 = np.asarray(data, dtype=np.float64)
    while np.diagonal(z18, axis1=-2, axis2=-1).any():
        buf(z18)
    z19 = np.asarray(data, dtype=np.float64)
    if cond:
        z19 = other
    np.diagonal(z19, axis1=-2, axis2=-1)
    z20 = np.asarray(data, dtype=np.float64)
    res3 = [np.diagonal(z20, axis1=-2, axis2=-1) for _ in range(2)]
    z21 = np.asarray(data, dtype=np.float64)
    fn = lambda: np.diagonal(z21, axis1=-2, axis2=-1)
    if np.__version__ >= '2.0':
        vg = np.asarray(data, dtype=np.float64)
        np.diagonal(vg, axis1=-2, axis2=-1)
    if hasattr(np, 'linalg'):
        hg = np.asarray(data, dtype=np.float64)
        np.trace(hg, axis1=-2, axis2=-1)
    try:
        tg = np.asarray(data, dtype=np.float64)
        np.linalg.diagonal(tg)
    except AttributeError:
        fb = np.asarray(data, dtype=np.float64)
        np.diagonal(fb, axis1=-2, axis2=-1)
    return res1, res2, res3, fn
";
    assert!(check(rule, flow_and_compat).is_empty());

    let scoped_negatives: &[(&str, &str)] = &[
        (
            "module_level",
            "import numpy as np\nx = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)\nd = np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "class_body",
            "import numpy as np\nclass C:\n    x = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)\n    d = np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "param_rebound",
            "import numpy as np\ndef f(x):\n    x = np.asarray(x, dtype=np.float64)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "later_rebind_local",
            "import numpy as np\ndef f(data):\n    x = np.asarray(data, dtype=np.float64)\n    d = np.diagonal(x, axis1=-2, axis2=-1)\n    x = data\n    return d\n",
        ),
        (
            "nonlocal_write",
            "import numpy as np\ndef f(data):\n    x = np.asarray(data, dtype=np.float64)\n    d = np.diagonal(x, axis1=-2, axis2=-1)\n    def mutate():\n        nonlocal x\n        x = data\n    return d, mutate\n",
        ),
        (
            "global_operand",
            "import numpy as np\ndef f(data):\n    global x\n    x = np.asarray(data, dtype=np.float64)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "different_module_bindings",
            "import numpy as np\nimport numpy as np2\ndef f(data):\n    x = np.asarray(data, dtype=np.float64)\n    return np2.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "from_import_direct",
            "from numpy import asarray, diagonal, float64\ndef f(data):\n    x = asarray(data, dtype=float64)\n    return diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "from_import_float64",
            "import numpy as np\nfrom numpy import float64\ndef f(data):\n    x = np.asarray(data, dtype=float64)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "relative_import",
            "import numpy\nfrom . import numpy as np\ndef f(data):\n    x = np.asarray(data, dtype=np.float64)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "shadowed_float_dtype",
            "import numpy as np\ndef f(data, float):\n    x = np.asarray(data, dtype=float)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n",
        ),
        (
            "nested_fn_outer_operand",
            "import numpy as np\ndef f(data):\n    x = np.asarray(data, dtype=np.float64)\n    def inner():\n        return np.diagonal(x, axis1=-2, axis2=-1)\n    return inner\n",
        ),
    ];
    for (label, src) in scoped_negatives {
        let hits = check(rule, src);
        assert!(hits.is_empty(), "unexpected hit in `{label}`: {hits:?}");
    }
}

#[test]
fn linalg_matrix_diagonal_trace_controls() {
    let rule = "linalg-matrix-diagonal-trace";
    let positive_fn = "\
def matrices():
    x = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)
    return np.diagonal(x, axis1=-2, axis2=-1)
";
    let control_modules: &[(&str, String)] = &[
        (
            "wildcard_positive",
            format!("import numpy as np\nfrom m import *\n{positive_fn}"),
        ),
        (
            "param_np",
            "import numpy as np\ndef f(np, data):\n    x = np.asarray(data, dtype=np.float64)\n    return np.diagonal(x, axis1=-2, axis2=-1)\n".into(),
        ),
        (
            "competing_import",
            format!("import numpy as np\nif flag:\n    import other as np\n{positive_fn}"),
        ),
        (
            "later_rebound_np",
            format!("import numpy as np\n{positive_fn}\nnp = other\n"),
        ),
        (
            "global_writer_np",
            format!("import numpy as np\n{positive_fn}\ndef change():\n    global np\n    np = other\n"),
        ),
        (
            "stdlib_user_proxy_descriptor_subclass",
            "\
import numpy as np
class Other:
    def diagonal(self, *args, **kwargs): return 2
    trace = diagonal
class Derived(Other):
    def diagonal(self, *args, **kwargs): return -2
    trace = diagonal
class Proxy:
    def __getattr__(self, key): return getattr(Derived(), key)
class Conditional:
    def __get__(self, instance, owner): raise AttributeError
class WithDescriptor(Other):
    diagonal = trace = Conditional()
class Sub(np.ndarray):
    def __array_function__(self, func, types, args, kwargs): return 42
s = {1} | {2}
f = frozenset({1}) & {1}
ok = 0 == bits & 1 == 0
obj = Derived()
obj.diagonal(s, axis1=-2, axis2=-1)
obj.trace(f, axis1=-2, axis2=-1)
proxy = Proxy()
proxy.trace(bits, axis1=-2, axis2=-1)
x = np.zeros((2, 2), dtype=np.float64).view(Sub)
np.diagonal(x, axis1=-2, axis2=-1)
np.trace(x, axis1=-2, axis2=-1)
np.trace(proxy, axis1=-2, axis2=-1)
WithDescriptor().trace(x, axis1=-2, axis2=-1)
".into(),
        ),
        (
            "control_builtin_shadow",
            "\
import numpy as np
float = int = set = frozenset = arbitrary
def f():
    x = np.array([1, 2], dtype=int)
    return np.trace(x, axis1=-2, axis2=-1), np.diagonal(x, axis1=-2, axis2=-1)
".into(),
        ),
        (
            "control_mixed_branch",
            "\
import numpy as np
def f(branch, unknown):
    x = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)
    if branch:
        x = unknown
    return np.trace(x, axis1=-2, axis2=-1), np.diagonal(x, axis1=-2, axis2=-1)
".into(),
        ),
    ];
    for (label, src) in control_modules {
        let hits = check(rule, src);
        assert!(hits.is_empty(), "unexpected hit in `{label}`: {hits:?}");
    }
}

#[test]
fn optional_numpy_scalar() {
    let rule = "optional-numpy-scalar";
    rewrite(
        rule,
        "value = res.fun.item() if isinstance(res.fun, np.floating) else res.fun",
        "value = float(res.fun)",
    );
    for fallback in ["-x", "float(-x)"] {
        rewrite(
            rule,
            &format!("(-x).item() if isinstance(x,np.floating) else {fallback}"),
            "float(-x)",
        );
    }
    for source in [
        "x.item() if isinstance(x,np.floating) else x",
        "import numpy\nx.item() if isinstance(x,np.floating) else x",
        "import numpy as np\ndef f(np,x): return x.item() if isinstance(x,np.floating) else x",
        "import numpy as np\nx.item() if isinstance(y,np.floating) else x",
    ] {
        assert!(check(rule, source).is_empty(), "{source}");
    }
}
