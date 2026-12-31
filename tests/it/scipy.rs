use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::diagnostics::Applicability::{Safe, Unsafe};
use xpx::registry::{RuleSet, Severity};

fn removed_keywords(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["scipy/removed-keyword".into()], &[])
        .expect("removed-keyword must be registered");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Error)
    );
    result.diagnostics
}

fn marked(source: &str) -> Vec<&str> {
    removed_keywords(source)
        .iter()
        .map(|d| &source[d.range])
        .collect()
}

#[test]
fn removed_keyword_examples() {
    let before = "
from scipy.sparse.linalg import cg
from scipy import linalg
from scipy.spatial import cKDTree
tree = cKDTree(points)
x, info = cg(A, b, tol=1e-8)
w = linalg.eigh(a, eigvals=(0, 2), eigvals_only=True)
dist, idx = tree.query(points, k=3, n_jobs=-1)
";
    let after = before
        .replace("tol=", "rtol=")
        .replace("eigvals=", "subset_by_index=")
        .replace("n_jobs=", "workers=");
    assert_eq!(marked(before), ["tol=1e-8", "eigvals=(0, 2)", "n_jobs=-1"]);
    let (fixed, count) = apply_fixes(before, &removed_keywords(before), false);
    assert_eq!(count, 3);
    assert_eq!(fixed, after);
    assert!(removed_keywords(&fixed).is_empty());
}

#[test]
fn removed_keyword_rewrites_and_applicability() {
    let imports = "
import scipy as sp
from scipy import stats, linalg as la, integrate
from scipy.sparse.linalg import gmres as solve
from scipy.spatial import KDTree as Tree
tree = Tree(points)
";
    for (before, after, safety) in [
        ("solve(A, b, restrt=5)", "solve(A, b, restart=5)", Safe),
        (
            "solve(A, b, restrt=5, restart=7)",
            "solve(A, b, restart=7)",
            Unsafe,
        ),
        ("solve(A, b, restrt=5, **kw)", "solve(A, b, **kw)", Unsafe),
        (
            "la.solve(A, b, sym_pos=True)",
            "la.solve(A, b, assume_a='pos')",
            Safe,
        ),
        (
            "la.eigvalsh(A, eigvals=pair)",
            "la.eigvalsh(A, subset_by_index=pair)",
            Safe,
        ),
        ("la.eigh(A, eigvals=pair, **kw)", "la.eigh(A, **kw)", Unsafe),
        (
            "la.eigh(A, subset_by_index=idx, eigvals=pair)",
            "la.eigh(A, subset_by_index=idx)",
            Unsafe,
        ),
        (
            "integrate.simpson(y, even='avg', x=x)",
            "integrate.simpson(y, x=x)",
            Unsafe,
        ),
        (
            "tree.query_ball_point(p, r, n_jobs=4)",
            "tree.query_ball_point(p, r, workers=4)",
            Unsafe,
        ),
        (
            "sp.spatial.cKDTree(x).query(p, n_jobs=-1)",
            "sp.spatial.cKDTree(x).query(p, workers=-1)",
            Safe,
        ),
        (
            "stats.kendalltau(x, y, initial_lexsort=True)",
            "stats.kendalltau(x, y)",
            Safe,
        ),
        ("stats.iqr(x, scale='raw')", "stats.iqr(x, scale=1.0)", Safe),
        (
            "stats.median_abs_deviation(x, scale='raw')",
            "stats.median_abs_deviation(x, scale=1.0)",
            Unsafe,
        ),
        (
            "sp.optimize.fmin_l_bfgs_b(f, x, disp=False)",
            "sp.optimize.fmin_l_bfgs_b(f, x)",
            Safe,
        ),
        (
            "sp.optimize.fmin_l_bfgs_b(f, x, iprint=-1)",
            "sp.optimize.fmin_l_bfgs_b(f, x)",
            Safe,
        ),
    ] {
        let source = format!("{imports}{before}");
        let diagnostics = removed_keywords(&source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert_eq!(
            diagnostics[0]
                .fix
                .as_ref()
                .map(xpx::diagnostics::Fix::applicability),
            Some(safety),
            "{before}"
        );
        let (output, count) = apply_fixes(&source, &diagnostics, true);
        assert_eq!(count, 1, "{before}");
        assert_eq!(output, format!("{imports}{after}"));
        assert!(removed_keywords(&output).is_empty(), "{output}");
    }
}

#[test]
fn removed_keyword_manual_cases_and_spans() {
    let source = "
from scipy.sparse import linalg as sl
from scipy import linalg as la, integrate
from scipy.spatial.distance import pdist as distance
sl.minres(A, b, tol=t, rtol=r)
sl.gmres(A, b, tol=t, **opts)
sl.qmr(A, b, atol='legacy')
sl.gcrotmk(A, b, None, t)
la.solve(A, b, sym_pos=True, **opts)
la.solve(A, b, *args, sym_pos=True)
la.solve(A, b, 0, 0, 0, 0, 'gen', sym_pos=True)
la.solve(A, b, sym_pos=False)
la.eigvalsh(A, turbo=False)
la.pinvh(A, cond=0, rcond=t)
integrate.cumulative_trapezoid(y, initial=-.25)
integrate.cumulative_trapezoid(y, initial=+3)
integrate.cumulative_trapezoid(y, initial=0x0)
integrate.cumulative_trapezoid(y, initial=1e-999)
distance(x, metric='wminkowski')
";
    let diagnostics = removed_keywords(source);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
    assert_eq!(
        marked(source),
        [
            "tol=t",
            "tol=t",
            "atol='legacy'",
            "sl.gcrotmk(A, b, None, t)",
            "sym_pos=True",
            "sym_pos=True",
            "sym_pos=True",
            "sym_pos=False",
            "turbo=False",
            "cond=0",
            "rcond=t",
            "initial=-.25",
            "initial=+3",
            "initial=0x0",
            "initial=1e-999",
            "distance(x, metric='wminkowski')"
        ]
    );
}

#[test]
fn removed_keyword_minres_tolerance_advice() {
    let source = "from scipy.sparse.linalg import minres as solve, tfqmr
\
solve(A, b, tol=t, atol='legacy')
\
solve(A, b, tol=t, rtol=r)
\
solve(A, b, tol=t, **opts)
\
solve(A, b, rtol=1e-5)
\
solve(A, b, atol=0.)
\
tfqmr(A, b, atol='legacy')
\
tfqmr(A, b, atol=0.)
\
tfqmr(A, b, tol=t)
\
def shadowed(solve):
    solve(A, b, tol=t, atol='legacy')
";
    let diagnostics = removed_keywords(source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| &source[d.range])
            .collect::<Vec<_>>(),
        [
            "tol=t",
            "atol='legacy'",
            "tol=t",
            "tol=t",
            "atol='legacy'",
            "tol=t"
        ]
    );
    let tol_message = "minres rejects tol= with TypeError. Specify the relative tolerance with rtol=; minres has no absolute tolerance parameter.";
    assert_eq!(diagnostics[0].message, tol_message);
    assert_eq!(
        diagnostics[1].message,
        "minres does not accept atol= and raises TypeError. Remove atol=; rtol= specifies relative tolerance only."
    );
    assert_eq!(diagnostics[2].message, tol_message);
    assert_eq!(diagnostics[3].message, tol_message);
    assert_eq!(
        diagnostics[4].message,
        "tfqmr rejects atol='legacy' and raises ValueError. Write a number for atol, such as 0.0, the default."
    );
    assert_eq!(
        diagnostics[5].message,
        "tfqmr no longer takes tol= and raises TypeError. Write rtol=, the relative tolerance, and set atol= if the old code relied on an absolute one."
    );
    assert_eq!(
        diagnostics[0]
            .fix
            .as_ref()
            .map(xpx::diagnostics::Fix::applicability),
        Some(Safe)
    );
    assert!(diagnostics[1..5].iter().all(|d| d.fix.is_none()));
    assert_eq!(
        diagnostics[5]
            .fix
            .as_ref()
            .map(xpx::diagnostics::Fix::applicability),
        Some(Safe)
    );
    let (fixed, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 2);
    assert_eq!(
        fixed,
        source
            .replace(
                "solve(A, b, tol=t, atol='legacy')\n",
                "solve(A, b, rtol=t, atol='legacy')\n"
            )
            .replacen("tfqmr(A, b, tol=t)", "tfqmr(A, b, rtol=t)", 1)
            .replace(
                "    solve(A, b, rtol=t, atol='legacy')",
                "    solve(A, b, tol=t, atol='legacy')"
            )
    );
}

#[test]
fn removed_keyword_tree_methods_and_worker_conflicts() {
    let source = "
from scipy.spatial import cKDTree as Tree
tree = Tree(x)
tree.query_ball_tree(other, r, n_jobs=1)
tree.query_pairs(r, n_jobs=2)
tree.count_neighbors(other, r, n_jobs=3)
tree.sparse_distance_matrix(other, d, n_jobs=4)
tree.query(x, workers=1, n_jobs=5)
tree.query(x, n_jobs=6, **opts)
tree.query(*args, n_jobs=7)
tree.query_ball_point(x, r, p, eps, w, n_jobs=8)
tree.other(x, n_jobs=9)
";
    assert_eq!(
        marked(source),
        [
            "n_jobs=1", "n_jobs=2", "n_jobs=3", "n_jobs=4", "n_jobs=5", "n_jobs=6", "n_jobs=7",
            "n_jobs=8"
        ]
    );
    assert!(removed_keywords(source).iter().all(|d| d.fix.is_none()));
}

#[test]
fn removed_keyword_skips_lookalikes_and_current_values() {
    let source = "
from scipy import linalg, integrate, stats, spatial
from scipy.sparse.linalg import cg
from numpy.linalg import pinv
def custom(cg, linalg, tree):
    cg(A, b, tol=t)
    linalg.solve(A, b, sym_pos=True)
    tree.query(x, n_jobs=-1)
tree = spatial.KDTree(x)
tree = model
tree.query(x, n_jobs=2)
pinv(x, rcond=t)
cg(A, b, None, *opts)
cg(A, b, None, t, *opts)
cg(A, b, atol=legacy, restrt=5)
stats.iqr(x, scale='normal')
stats.iqr(x, scale=r'raw')
spatial.distance.pdist(x, other='wminkowski')
integrate.cumulative_trapezoid(y, initial=None)
integrate.cumulative_trapezoid(y, initial=-0_0.0e+12)
integrate.cumulative_trapezoid(y, initial=+0)
integrate.cumulative_trapezoid(y, initial=offset)
";
    assert!(removed_keywords(source).is_empty());
}

#[test]
fn removed_keyword_deletions_preserve_comments_and_safe_mode_keeps_effects() {
    let source = "
from scipy.optimize import fmin_l_bfgs_b
fmin_l_bfgs_b(f, x, iprint=-1, disp=False)
fmin_l_bfgs_b(f, x, disp=log())
fmin_l_bfgs_b(f, x, disp=(  # keep
    False))
";
    let diagnostics = removed_keywords(source);
    assert_eq!(diagnostics.len(), 4);
    assert_eq!(
        apply_fixes(source, &diagnostics, false),
        (source.replace(", iprint=-1, disp=False", ""), 2)
    );
    assert!(diagnostics.last().is_some_and(|d| d.fix.is_none()));
}

fn removed_names(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["scipy/removed-in-scipy".into()], &[])
        .expect("removed-in-scipy must be registered");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Error)
    );
    result.diagnostics
}

fn marked_names(source: &str) -> Vec<&str> {
    removed_names(source)
        .iter()
        .map(|d| &source[d.range])
        .collect()
}

#[test]
fn removed_in_scipy_example() {
    let source = "\
import scipy
from scipy import integrate, signal, stats
from scipy.misc import comb
area = integrate.trapz(y, x)
window = signal.hann(64)
p = stats.binom_test(k, n)
angle = scipy.pi * frac
";
    assert_eq!(
        marked_names(source),
        [
            "scipy.misc",
            "integrate.trapz",
            "signal.hann",
            "stats.binom_test",
            "scipy.pi"
        ]
    );
    // The spec gives scipy.misc and binom_test no fix. The np fix adds the import that it needs.
    let (fixed, count) = apply_fixes(source, &removed_names(source), false);
    assert_eq!(count, 3);
    assert_eq!(
        fixed,
        "\
import scipy
from scipy import integrate, signal, stats
from scipy.misc import comb
import numpy as np
area = integrate.trapezoid(y, x)
window = signal.windows.hann(64)
p = stats.binom_test(k, n)
angle = np.pi * frac
"
    );
}

#[test]
fn removed_in_scipy_attribute_fixes() {
    let imports = "
import numpy as np
import scipy as sp
import scipy.stats
import scipy.integrate as si
from scipy import linalg, misc, signal, sparse, special, stats
";
    for (before, after, safety) in [
        ("si.simps(y)", "si.simpson(y)", Safe),
        (
            "sp.integrate.cumtrapz(y)",
            "sp.integrate.cumulative_trapezoid(y)",
            Safe,
        ),
        ("signal.tukey(8)", "signal.windows.tukey(8)", Safe),
        ("signal.dpss(8, 2)", "signal.windows.dpss(8, 2)", Unsafe),
        ("signal.lsim2(s)", "signal.lsim(s)", Unsafe),
        ("linalg.pinv2(x)", "linalg.pinv(x)", Unsafe),
        ("linalg.expm3(x)", "linalg.expm(x)", Unsafe),
        ("linalg.kron(a, b)", "np.kron(a, b)", Unsafe),
        ("linalg.slogdet(a)", "np.linalg.slogdet(a)", Unsafe),
        ("sparse.speye(3)", "sparse.eye(3)", Unsafe),
        (
            "sparse.cs_graph_components(x)",
            "sparse.csgraph.connected_components(x)",
            Unsafe,
        ),
        (
            "special.btdtri(a, b, p)",
            "special.betaincinv(a, b, p)",
            Unsafe,
        ),
        ("stats.gilbrat", "stats.gibrat", Unsafe),
        (
            "stats.find_repeats(x)",
            "stats.mstats.find_repeats(x)",
            Unsafe,
        ),
        ("stats.chisqprob(c, d)", "stats.chi2.sf(c, d)", Unsafe),
        (
            "scipy.stats.betai(a, b, x)",
            "scipy.special.betainc(a, b, x)",
            Unsafe,
        ),
        ("sp.misc.face()", "sp.datasets.face()", Unsafe),
        ("scipy.comb(5, 2)", "scipy.special.comb(5, 2)", Unsafe),
        ("sp.array([1])", "np.array([1])", Safe),
        ("scipy.sqrt(x)", "np.sqrt(x)", Unsafe),
    ] {
        let source = format!("{imports}{before}");
        let mut diagnostics = removed_names(&source);
        diagnostics.retain(|d| d.range.start().to_usize() >= imports.len());
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert_eq!(
            diagnostics[0]
                .fix
                .as_ref()
                .map(xpx::diagnostics::Fix::applicability),
            Some(safety),
            "{before}"
        );
        let (fixed, _) = apply_fixes(&source, &diagnostics, true);
        assert_eq!(fixed, format!("{imports}{after}"));
    }
}

#[test]
fn removed_in_scipy_import_fixes() {
    for (before, after, safety) in [
        (
            "from scipy.integrate import trapz",
            "from scipy.integrate import trapezoid as trapz",
            Safe,
        ),
        (
            "from scipy.integrate import simps as s\ns(y, x)",
            "from scipy.integrate import simpson as s\ns(y, x)",
            Unsafe,
        ),
        (
            "from scipy.linalg import expm2",
            "from scipy.linalg import expm as expm2",
            Unsafe,
        ),
        (
            "from scipy.signal import hann, dpss as d",
            "from scipy.signal.windows import hann, dpss as d",
            Unsafe,
        ),
        (
            "def f():\n    from scipy.signal import (hann, lfilter as lf, kaiser)\n    return hann",
            "def f():\n    from scipy.signal import lfilter as lf\n    from scipy.signal.windows import hann, kaiser\n    return hann",
            Unsafe,
        ),
        (
            "if x: from scipy.stats import norm, find_repeats",
            "if x: from scipy.stats import norm; from scipy.stats.mstats import find_repeats",
            Unsafe,
        ),
        (
            "x = 1; \\\nfrom scipy import pi, stats",
            "x = 1; \\\nfrom scipy import stats; from numpy import pi",
            Unsafe,
        ),
    ] {
        let diagnostics = removed_names(before);
        assert!(!diagnostics.is_empty(), "{before}");
        assert!(
            diagnostics.iter().any(|d| d.fix.is_some())
                && diagnostics
                    .iter()
                    .filter_map(|d| d.fix.as_ref())
                    .all(|f| f.applicability() == safety),
            "{before}"
        );
        let (fixed, _) = apply_fixes(before, &diagnostics, true);
        assert_eq!(fixed, after);
        assert!(removed_names(&fixed).is_empty(), "{fixed}");
    }
}

#[test]
fn removed_in_scipy_without_a_fix() {
    let source = "
import scipy.misc.common as common, scipy.misc
from scipy import misc as m, derivative
from scipy.interpolate import interp2d
from scipy.linalg import slogdet
from scipy.sparse import cs_graph_components
from scipy.spatial import distance
from scipy.stats import chisqprob, erfc
from scipy.signal import (
    hann,  # window
    lfilter,
)
from scipy import stats, optimize, ndimage, interpolate, signal, special
m.comb(5, 2)
m.anything
stats.erfc(x)
distance.wminkowski(u, v, p, w)
optimize.anneal(f, x)
ndimage.imread(p)
interpolate.interp2d(x, y, z)
signal.cwt(x, signal.ricker, w)
special.sph_harm(m, n, t, p)
";
    let diagnostics = removed_names(source);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
    assert_eq!(
        marked_names(source),
        [
            "scipy.misc.common",
            "scipy.misc",
            "derivative",
            "misc",
            "interp2d",
            "slogdet",
            "cs_graph_components",
            "chisqprob",
            "erfc",
            "hann",
            "m.comb",
            "m.anything",
            "stats.erfc",
            "distance.wminkowski",
            "optimize.anneal",
            "ndimage.imread",
            "interpolate.interp2d",
            "signal.cwt",
            "signal.ricker",
            "special.sph_harm",
        ]
    );
}

#[test]
fn removed_in_scipy_names_numpy_only_where_it_is_bound() {
    let fixed = |source: &str| apply_fixes(source, &removed_names(source), true).0;
    assert_eq!(
        fixed("import numpy\nimport scipy\nscipy.pi"),
        "import numpy\nimport scipy\nnumpy.pi"
    );
    assert_eq!(
        fixed("import scipy\nscipy.pi + scipy.e"),
        "import scipy\nimport numpy as np\nnp.pi + np.e"
    );
    for source in [
        "import scipy\nnp = 3\nscipy.pi",
        "import scipy\ndef f(np):\n    return scipy.pi",
        "import scipy\ndef f():\n    a = scipy.pi\n    import numpy as np\n    return np, a",
        "import scipy\nfrom tools import *\ndef f():\n    return scipy.linalg.tril",
        "import scipy\n(scipy  # keep\n .linalg.tril)",
    ] {
        assert!(
            removed_names(source).iter().all(|d| d.fix.is_none()),
            "{source}"
        );
        assert_eq!(fixed(source), source);
    }
}

#[test]
fn removed_in_scipy_skips_compat_code_and_lookalikes() {
    let source = "
import scipy
import other as sp
from scipy import integrate, stats, signal
from .scipy.integrate import trapz
from .scipy import misc
from scipy.integrate import trapezoid, simpson
try:
    from scipy.integrate import cumulative_trapezoid
except (ImportError, ValueError):
    from scipy.integrate import cumtrapz as cumulative_trapezoid
if scipy.__version__ < '1.6':
    def area(y):
        return integrate.trapz(y)
area = integrate.simps if parse_version(v) < old else simpson
area = integrate.trapezoid if hasattr(integrate, 'trapezoid') else integrate.trapz
def shadowed(integrate, stats):
    return integrate.trapz(y), stats.erfc(x)
scipy.pi = 3
sp.pi
signal.windows.hann(8)
stats.norm.pdf(x)
scipy.fft.fft(x)
model.trapz(y)
";
    assert!(
        removed_names(source).is_empty(),
        "{:?}",
        marked_names(source)
    );

    let reported = "
import scipy
from scipy import integrate
if hasattr(space, 'x') or hasattr(spam, 'y'):
    integrate.trapz(y)
try:
    integrate.simps(y)
except ValueError:
    pass
scipy.e += 1
";
    assert_eq!(
        marked_names(reported),
        ["integrate.trapz", "integrate.simps", "scipy.e"]
    );
}

fn deprecated_names(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["scipy/deprecated-in-scipy".into()], &[])
        .expect("deprecated-in-scipy must be registered");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Warning)
    );
    result.diagnostics
}

fn marked_deprecated(source: &str) -> Vec<&str> {
    deprecated_names(source)
        .iter()
        .map(|d| &source[d.range])
        .collect()
}

#[test]
fn deprecated_in_scipy_example() {
    let before = "
import scipy
from scipy.ndimage.filters import gaussian_filter
from scipy.stats.stats import pearsonr
smooth = scipy.sparse.linalg.isolve.cg(A, b)
cell = scipy.spatial.tsearch(tri, points)
D = scipy.spatial.distance_matrix(X, Y)
";
    let after = "
import scipy
from scipy.ndimage import gaussian_filter
from scipy.stats import pearsonr
smooth = scipy.sparse.linalg.cg(A, b)
cell = tri.find_simplex(points)
D = scipy.spatial.distance_matrix(X, Y)
";
    let diagnostics = deprecated_names(before);
    assert_eq!(
        marked_deprecated(before),
        [
            "scipy.ndimage.filters",
            "scipy.stats.stats",
            "scipy.sparse.linalg.isolve.cg",
            "scipy.spatial.tsearch(tri, points)",
            "scipy.spatial.distance_matrix",
        ]
    );
    assert_eq!(
        diagnostics[2].message,
        "scipy.sparse.linalg.isolve is a private module that SciPy deprecated, and \
         scipy.sparse.linalg.isolve.cg warns with DeprecationWarning on SciPy 1.18.1. Write \
         scipy.sparse.linalg.cg, which is the same object."
    );
    // cdist takes other arguments, so the last line has no fix.
    let (fixed, count) = apply_fixes(before, &diagnostics, false);
    assert_eq!((fixed.as_str(), count), (after, 4));
    assert_eq!(marked_deprecated(after), ["scipy.spatial.distance_matrix"]);
}

#[test]
fn deprecated_in_scipy_rewrites_and_applicability() {
    let imports = "
import scipy as sp
from scipy import cluster, spatial, stats as st
";
    for (before, after, safety) in [
        ("sp.constants.codata.unit", "sp.constants.unit", Safe),
        ("st.stats.pearsonr(x, y)", "st.pearsonr(x, y)", Safe),
        ("(st.stats).pearsonr(x, y)", "(st).pearsonr(x, y)", Safe),
        (
            "sp.stats.mstats_basic.argstoarray",
            "sp.stats.mstats.argstoarray",
            Safe,
        ),
        // The public module of SciPy 1.7 lacks this name.
        ("spatial.qhull.QhullError", "spatial.QhullError", Unsafe),
        (
            "from scipy.spatial.qhull import Delaunay as D, QhullError",
            "from scipy.spatial import Delaunay as D, QhullError",
            Unsafe,
        ),
        // The public module of SciPy 1.8 held another function of this name.
        ("sp.special.specfun.lqmn", "sp.special.lqmn", Unsafe),
        ("sp.special.basic.lqmn", "sp.special.lqmn", Safe),
        (
            "from scipy.stats.stats import (\n    pearsonr as r,  # keep\n    spearmanr,\n)",
            "from scipy.stats import (\n    pearsonr as r,  # keep\n    spearmanr,\n)",
            Safe,
        ),
        (
            "from scipy.stats.mstats_extras import hdquantiles",
            "from scipy.stats.mstats import hdquantiles",
            Safe,
        ),
        (
            "import scipy.io.arff.arffread",
            "import scipy.io.arff",
            Unsafe,
        ),
        (
            "import os, scipy.stats.mstats_basic as ms",
            "import os, scipy.stats.mstats as ms",
            Unsafe,
        ),
        ("cluster.vq.py_vq(x, y)", "cluster.vq.vq(x, y)", Unsafe),
        (
            "from scipy.cluster.vq import kmeans, py_vq",
            "from scipy.cluster.vq import kmeans, vq as py_vq",
            Unsafe,
        ),
        (
            "from scipy.cluster.vq import py_vq as q",
            "from scipy.cluster.vq import vq as q",
            Unsafe,
        ),
        (
            "spatial.tsearch(Delaunay(p), (a, b))",
            "Delaunay(p).find_simplex((a, b))",
            Safe,
        ),
        (
            "def f():\n    spatial.tsearch(h['t'], (yield))",
            "def f():\n    h['t'].find_simplex((yield))",
            Safe,
        ),
        (
            "spatial.tsearch(\n    holder\n    .tri,\n    xi,\n)",
            "(holder\n    .tri).find_simplex(xi)",
            Safe,
        ),
    ] {
        let source = format!("{imports}{before}");
        let diagnostics = deprecated_names(&source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert_eq!(
            diagnostics[0]
                .fix
                .as_ref()
                .map(xpx::diagnostics::Fix::applicability),
            Some(safety),
            "{before}"
        );
        let (output, count) = apply_fixes(&source, &diagnostics, true);
        assert_eq!(count, 1, "{before}");
        assert_eq!(output, format!("{imports}{after}"));
        assert!(deprecated_names(&output).is_empty(), "{output}");
    }
}

#[test]
fn deprecated_in_scipy_manual_cases() {
    let imports = "
import scipy
from scipy import interpolate, spatial
";
    for (line, marked, message) in [
        ("import scipy.odr as o", "scipy.odr", "odrpack"),
        ("import scipy.odr.models", "scipy.odr.models", "odrpack"),
        ("from scipy.odr import *", "scipy.odr", "odrpack"),
        ("from scipy import odr", "odr", "odrpack"),
        ("scipy.odr.Model(f)", "scipy.odr", "odrpack"),
        (
            "from scipy.linalg import basic as b",
            "basic",
            "The public names are in scipy.linalg.",
        ),
        (
            "from scipy.stats import mstats_extras",
            "mstats_extras",
            "scipy.stats.mstats_extras is a private module",
        ),
        (
            "from scipy.linalg.basic import *",
            "scipy.linalg.basic",
            "raises ImportError on SciPy 1.18.1. Import from scipy.linalg.",
        ),
        (
            "from scipy.linalg.basic import solve, py",
            "scipy.linalg.basic",
            "raises ImportError",
        ),
        (
            "from scipy.sparse.linalg.isolve.iterative import cg",
            "scipy.sparse.linalg.isolve.iterative",
            "Import from scipy.sparse.linalg.",
        ),
        (
            "scipy.stats.mvn.mvnun(a)",
            "scipy.stats.mvn.mvnun",
            "raises AttributeError on SciPy 1.18.1. Import the public names from scipy.stats.",
        ),
        (
            "(scipy.stats  # why\n .stats.pearsonr)",
            "scipy.stats  # why\n .stats.pearsonr",
            "which is the same object",
        ),
        (
            "spatial.tsearch(tri, xi=p)",
            "spatial.tsearch(tri, xi=p)",
            "Write tri.find_simplex(xi)",
        ),
        (
            "spatial.tsearch(tri, *p)",
            "spatial.tsearch(tri, *p)",
            "Write tri.find_simplex(xi)",
        ),
        (
            "spatial.tsearch(a or b, p)",
            "spatial.tsearch(a or b, p)",
            "Write tri.find_simplex(xi)",
        ),
        (
            "from scipy.spatial import tsearch",
            "tsearch",
            "warns with DeprecationWarning when called. Write tri.find_simplex(xi)",
        ),
        (
            "f = spatial.minkowski_distance",
            "spatial.minkowski_distance",
            "metric=\"minkowski\"",
        ),
        (
            "from scipy.spatial import minkowski_distance_p as m",
            "minkowski_distance_p",
            "raised to the power p",
        ),
        (
            "interpolate.lagrange(x, y)",
            "interpolate.lagrange",
            "BarycentricInterpolator",
        ),
        (
            "from scipy.interpolate import pade",
            "pade",
            "scipy.interpolate.pade is deprecated since SciPy 1.18.0",
        ),
        (
            "interpolate.approximate_taylor_polynomial(f, 0, 3, 1)",
            "interpolate.approximate_taylor_polynomial",
            "FFT of f",
        ),
    ] {
        let source = format!("{imports}{line}");
        let diagnostics = deprecated_names(&source);
        assert_eq!(marked_deprecated(&source), [marked]);
        assert!(diagnostics[0].fix.is_none(), "{line}");
        assert!(
            diagnostics[0].message.contains(message),
            "{line}: {}",
            diagnostics[0].message
        );
    }
}

#[test]
fn deprecated_in_scipy_skips_compat_code_and_lookalikes() {
    let source = "
import scipy
import other as sp
from scipy import spatial, stats
from .scipy.stats.stats import pearsonr
from .scipy import odr
from scipy.stats import mstats, pearsonr
try:
    from scipy.ndimage import gaussian_filter
except ImportError:
    from scipy.ndimage.filters import gaussian_filter
if scipy.__version__ < '1.8':
    import scipy.stats.stats
    r = scipy.stats.stats.pearsonr
def shadowed(stats, spatial):
    return stats.stats.pearsonr(x, y), spatial.tsearch(tri, p)
sp.stats.stats.pearsonr
scipy.stats.stats.pearsonr = fake
del scipy.stats.stats.pearsonr
scipy.odr = fake
f = spatial.tsearch
m = scipy.stats.stats
stats.mstats.argstoarray(x)
spatial.distance.cdist(x, y)
scipy.cluster.vq.vq(x, y)
model.tsearch(tri, p)
";
    assert!(
        deprecated_names(source).is_empty(),
        "{:?}",
        marked_deprecated(source)
    );
}

fn scipy_rule(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules =
        RuleSet::from_selectors(&[format!("scipy/{rule}")], &[]).expect("registered SciPy rule");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

#[test]
fn deprecated_argument_forms() {
    let source = r#"from scipy.signal import lombscargle as power
from scipy import optimize, linalg
power(t, y, freqs, precenter=True)
power(t, y, freqs, precenter=False)
power(t, y, freqs, flag)
power(t, y - y.mean(), freqs)
power(t, y, *args, flag)
optimize.linprog(c, A_ub=A, b_ub=b, method="interior-point")
optimize.linprog(c, A_ub=A, b_ub=b, method="highs")
linalg.qr(a, lwork=n)
"#;
    let diagnostics = scipy_rule("deprecated-argument", source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| &source[d.range])
            .collect::<Vec<_>>(),
        [
            "precenter=True",
            "precenter=False",
            "power(t, y, freqs, flag)",
            "method=\"interior-point\"",
            "lwork=n"
        ]
    );
    assert_eq!(
        apply_fixes(source, &diagnostics, false),
        (source.replace(", precenter=False", ""), 1)
    );
    assert_eq!(apply_fixes(source, &diagnostics, true).1, 3);
}

#[test]
fn distance_per_pair_rewrites_only_rectangular_comprehensions() {
    let source = "import numpy as np
from scipy.spatial import distance
D = np.array([[distance.euclidean(a, b) for b in Y] for a in X])
filtered = np.array([[distance.euclidean(a, b) for b in Y if b] for a in X])
dependent = np.array([[distance.euclidean(a, b) for b in a] for a in X])
distance.euclidean(a, b)
";
    let diagnostics = scipy_rule("distance-per-pair", source);
    assert_eq!(diagnostics.len(), 3);
    assert_eq!(
        apply_fixes(source, &diagnostics, true),
        (
            source.replace(
                "np.array([[distance.euclidean(a, b) for b in Y] for a in X])",
                "distance.cdist(X, Y, \"euclidean\")"
            ),
            1
        )
    );
}

#[test]
fn empty_csr_writes_distinguish_qualified_and_bare_constructors() {
    let source = "from scipy import sparse
from scipy.sparse import csc_array
def build(self):
    A = sparse.csr_matrix((n, n))
    for i, j, v in triples:
        A[i, j] = v
    self.b = csc_array(X.shape)
    self.b[1, :] += v
    C = sparse.csr_array((data, ij))
    C[0] = 2
    D = sparse.csr_array((n, n))
    D = D.tolil()
    D[0] = 1
";
    let diagnostics = scipy_rule("empty-csr-write", source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| &source[d.range])
            .collect::<Vec<_>>(),
        ["sparse.csr_matrix", "csc_array(X.shape)"]
    );
    assert_eq!(
        apply_fixes(source, &diagnostics, true),
        (source.replace("csr_matrix", "lil_matrix"), 1)
    );
}

#[test]
fn exact_symmetry_import_and_conflicts() {
    let source = "import scipy
import numpy as np
if not np.array_equal(matrix, matrix.T):
    raise ValueError('matrix must be symmetric')
np.array_equal(a,b.T)
np.array_equal(a,a.T,equal_nan=True)
";
    let diagnostics = scipy_rule("exact-symmetry-check", source);
    assert_eq!(diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("from scipy.linalg import issymmetric"));
    assert!(fixed.contains("if not issymmetric(matrix):"));
    let shadowed = format!("issymmetric = other\n{source}");
    assert!(
        scipy_rule("exact-symmetry-check", &shadowed)[0]
            .fix
            .is_none()
    );
}

#[test]
fn expm1_over_rate_matches_the_same_rate() {
    let source = "import scipy, math
var = sigma**2 * -math.expm1(-2.0 * kappa * dt) / (2.0 * kappa)
var = sigma**2 * dt * scipy.special.exprel(-2.0 * kappa * dt)
other = -math.expm1(-2 * kappa * dt) / (2 * another)
";
    let diagnostics = scipy_rule("expm1-over-rate", source);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        &source[diagnostics[0].range],
        "math.expm1(-2.0 * kappa * dt)"
    );
}

#[test]
fn expectile_requires_consistent_weights_and_counts() {
    let source = "import scipy
import numpy as np
def f(sample,tau):
    values = np.sort(sample)
    lower = np.cumsum(values)
    upper = np.cumulative_sum(values[::-1], include_initial=True)[-2::-1]
    k = np.arange(1, values.size + 1)
    means = ((1 - tau) * lower + tau * upper) / ((1 - tau) * k + tau * (values.size - k))
    return float(means[max(1, np.count_nonzero(means > values)) - 1])
";
    assert_eq!(scipy_rule("hand-rolled-expectile", source).len(), 1);
    for other in [
        source.replace("tau * upper", "p * upper"),
        source.replace("size - k", "size - j"),
        source
            .replace("cumsum", "sum")
            .replace("cumulative_sum", "sum"),
    ] {
        assert!(scipy_rule("hand-rolled-expectile", &other).is_empty());
    }
}

#[test]
fn permutation_test_requires_rows_of_copies() {
    let source = "import scipy
import numpy as np
shuffled = rng.permuted(np.tile(values, (n, 1)), axis=1)
reference = np.array([statistic(row) for row in shuffled])
pvalue = (1 + np.count_nonzero(reference >= observed)) / (1 + n)
";
    assert_eq!(scipy_rule("hand-rolled-permutation-test", source).len(), 1);
    for other in [
        source.replace("axis=1", "axis=0"),
        source.replace("(n, 1)", "(n, 2)"),
        source.replace("np.tile", "obj.tile"),
    ] {
        assert!(scipy_rule("hand-rolled-permutation-test", &other).is_empty());
    }
}

#[test]
fn normal_pdf_numpy_rewrite_and_scalar_manual_case() {
    let source = "import scipy, math
import numpy as np
density = np.exp(-0.5 * z * z) / np.sqrt(2.0 * np.pi)
other = np.exp(-0.5 * z ** 2) / np.sqrt(2 * np.pi)
scalar = math.exp(-0.5 * u ** 2) / math.sqrt(2 * math.pi)
wrong = np.exp(-0.5 * z * u) / np.sqrt(2 * np.pi)
";
    let diagnostics = scipy_rule("hand-written-normal-pdf", source);
    assert_eq!(diagnostics.len(), 3);
    assert!(diagnostics[2].fix.is_none());
    for diagnostic in &diagnostics[..2] {
        let (fixed, count) = apply_fixes(source, std::slice::from_ref(diagnostic), true);
        assert_eq!(count, 1);
        assert!(fixed.contains("from scipy.stats import norm"));
        assert!(fixed.contains("= norm.pdf(z)"));
    }
}

#[test]
fn legacy_api_only_renames_qualified_sum_calls() {
    let source = "from scipy import ndimage, stats
from scipy.ndimage import sum
totals = ndimage.sum(image, labels, index)
stat, p = stats.ranksums(x, y)
callback = ndimage.sum
sum(image)
def f(ndimage):
    return ndimage.sum(image)
";
    let diagnostics = scipy_rule("legacy-api", source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| &source[d.range])
            .collect::<Vec<_>>(),
        ["ndimage.sum", "stats.ranksums(x, y)"]
    );
    assert_eq!(
        apply_fixes(source, &diagnostics, false),
        (
            source.replace("ndimage.sum(image,", "ndimage.sum_labels(image,"),
            1
        )
    );
}

#[test]
fn legacy_fftpack_requires_all_imports_to_be_compatible() {
    let source = "from scipy import fftpack
y = fftpack.dct(x)
from scipy.fftpack import dct as transform, fft2
from scipy.fftpack import fft, irfft
from scipy.fftpack import *
import scipy.fftpack as old
from .scipy.fftpack import fft
from scipy import fft
y = fft.dct(x)
";
    let diagnostics = scipy_rule("legacy-fftpack", source);
    assert_eq!(diagnostics.len(), 5);
    assert_eq!(
        apply_fixes(source, &diagnostics, true),
        (
            source.replace("scipy.fftpack import dct", "scipy.fft import dct"),
            1
        )
    );
}

#[test]
fn legacy_interpolate_spline_example() {
    let source = "from scipy import interpolate
tck = interpolate.splrep(x, y, s=0.1)
smooth = interpolate.splev(grid, tck)
";
    let diagnostics = scipy_rule("legacy-interpolate", source);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert_eq!(
        fixed,
        "from scipy import interpolate
tck = interpolate.make_splrep(x, y, s=0.1)
smooth = tck(grid)
"
    );
    assert!(scipy_rule("legacy-interpolate", &fixed).is_empty());
}

#[test]
fn legacy_interpolate_variants() {
    for (call, expected) in [
        ("interp1d(x,y)", "make_interp_spline(x, y, k=1, axis=-1)"),
        ("Rbf(x,y)", "RBFInterpolator(x[:, None], y)"),
        ("UnivariateSpline(x,y,s=0)", "make_splrep(x, y, s=0)"),
        (
            "InterpolatedUnivariateSpline(x,y)",
            "make_interp_spline(x, y)",
        ),
        ("splprep(points,s=1)", "make_splprep(points,s=1)"),
        ("splev(x,tck,der=1)", "BSpline(*tck)(x, nu=1)"),
        ("splint(a,b,tck)", "BSpline(*tck).integrate(a, b)"),
        ("sproot(tck)", "PPoly.from_spline(tck).roots()"),
        ("splder(tck,2)", "BSpline(*tck).derivative(2)"),
        ("splantider(tck)", "BSpline(*tck).antiderivative()"),
    ] {
        let source = format!("from scipy import interpolate as ip\ny = ip.{call}");
        let diagnostics = scipy_rule("legacy-interpolate", &source);
        assert_eq!(diagnostics.len(), 1);
        assert!(
            apply_fixes(&source, &diagnostics, true)
                .0
                .ends_with(expected),
            "{call}"
        );
    }
    for call in [
        "LSQUnivariateSpline(x,y,t,k=2)",
        "spalde(x,tck)",
        "interp1d(x,y,fill_value=0)",
    ] {
        let source = format!("import scipy\ny = scipy.interpolate.{call}");
        assert!(scipy_rule("legacy-interpolate", &source)[0].fix.is_none());
    }
}

#[test]
fn legacy_odeint_adapts_callbacks_and_preserves_time_first() {
    let source = "from scipy.integrate import odeint
ys = odeint(lambda y, t: -k * y, y0, t)
";
    let diagnostics = scipy_rule("legacy-odeint", source);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("import odeint, solve_ivp"));
    assert!(fixed.contains("ys = solve_ivp(lambda t, y: -k * y, (t[0], t[-1]), y0, t_eval=t).y.T"));
    assert!(scipy_rule("legacy-odeint", &fixed).is_empty());
    let source = "from scipy import integrate as i
i.odeint(f,y0,t,tfirst=True)
i.odeint(f,y0,t,args=(a,),rtol=tol)
i.odeint(f,y0,t,full_output=True)
i.odeint(f,y0,get_times())
";
    let diagnostics = scipy_rule("legacy-odeint", source);
    assert_eq!(diagnostics.len(), 4);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("i.solve_ivp(f, (t[0], t[-1]), y0, t_eval=t).y.T"));
    assert!(fixed.contains("lambda t, y, *args: f(y, t, *args)"));
}

#[test]
fn legacy_optimize_example_and_result_shapes() {
    let imports = "from scipy import optimize\n";
    for (before, after) in [
        (
            "fmin_bfgs(f, x0, fprime=grad, disp=False)",
            r#"minimize(f, x0, jac=grad, method="BFGS").x"#,
        ),
        ("fmin(f, x0)", r#"minimize(f, x0, method="Nelder-Mead").x"#),
        (
            "fminbound(f, a, b)",
            r#"minimize_scalar(f, bounds=(a, b), method="bounded").x"#,
        ),
        (
            "golden(f, brack=pair)",
            r#"minimize_scalar(f, bracket=pair, method="golden").x"#,
        ),
        ("leastsq(f, x0)[0]", "least_squares(f, x0).x"),
        ("fsolve(f, x0)", "root(f, x0).x"),
        ("newton_krylov(f, x0)", r#"root(f, x0, method="krylov").x"#),
        (
            "fmin_l_bfgs_b(f, x0, approx_grad=True)[0]",
            r#"minimize(f, x0, method="L-BFGS-B").x"#,
        ),
    ] {
        let source = format!("{imports}xopt = optimize.{before}");
        let diagnostics = scipy_rule("legacy-optimize", &source);
        assert_eq!(
            apply_fixes(&source, &diagnostics, true),
            (format!("{imports}xopt = optimize.{after}"), 1)
        );
    }
    for before in [
        "leastsq(f,x0)",
        "fmin_tnc(f,x0)",
        "fmin(f,x0,full_output=True)",
        "fmin_cobyla(f,x0,cons)",
        "fmin_slsqp(f,x0,**opts)",
    ] {
        let source = format!("{imports}optimize.{before}");
        assert!(scipy_rule("legacy-optimize", &source)[0].fix.is_none());
    }
}

#[test]
fn legacy_optimize_import_alias_and_lookalikes() {
    let source = "from scipy.optimize import broyden1 as solve
solve(f, x0)
other.fmin(f, x0)
def run(solve):
    return solve(f, x0)
";
    let diagnostics = scipy_rule("legacy-optimize", source);
    assert_eq!(diagnostics.len(), 1);
    let (fixed, _) = apply_fixes(source, &diagnostics, true);
    assert!(fixed.contains("import broyden1 as solve, root"));
    assert!(fixed.contains("root(f, x0, method=\"broyden1\").x"));
}

#[test]
fn legacy_spline_does_not_call_an_unconverted_tuple() {
    let source = "from scipy import interpolate as ip
tck = ip.splrep(x, y, per=True)
smooth = ip.splev(grid, tck)
";
    let diagnostics = scipy_rule("legacy-interpolate", source);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(apply_fixes(source, &diagnostics, true).1, 0);
}

#[test]
fn legacy_spline_boundary_knots_and_derivatives() {
    let source = "import numpy as np
from scipy import interpolate as ip
lsq = ip.LSQUnivariateSpline(x, y, knots)
spline = ip.BSpline(t, c, k)
derivatives = ip.spalde(x, spline)
";
    let diagnostics = scipy_rule("legacy-interpolate", source);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("ip.make_lsq_spline(x, y, [x[0]] * 4 + [*(knots)] + [x[-1]] * 4)"));
    assert!(fixed.contains("np.asarray([spline(x, nu=order) for order in range(spline.k + 1)])"));
    assert!(scipy_rule("legacy-interpolate", &fixed).is_empty());
}

#[test]
fn audit5_scipy_regressions() {
    // 1. Mixed moved imports attach the shared replacement to one diagnostic only.
    let mixed = "from scipy import pi, e, special\n";
    let d_mixed = scipy_rule("removed-in-scipy", mixed);
    assert_eq!(d_mixed.len(), 2);
    assert_eq!(d_mixed.iter().filter(|d| d.fix.is_some()).count(), 1);
    let (fixed_mixed, count) = apply_fixes(mixed, &d_mixed, true);
    assert_eq!(count, 1);
    assert!(fixed_mixed.contains("from scipy import special"));
    assert!(fixed_mixed.contains("from numpy import pi, e"));

    // 2. Writes/deletions on scipy.e / scipy.pi withhold fixes.
    let write_del = "import scipy\nscipy.e += 1\ndel scipy.pi\n";
    let d_wd = scipy_rule("removed-in-scipy", write_del);
    assert_eq!(d_wd.len(), 2);
    assert!(d_wd.iter().all(|d| d.fix.is_none()));

    // 3. Incompatible integrate kwargs withhold safe rename.
    let bad_int = "import scipy.integrate\nscipy.integrate.simps(y, even='avg')\nscipy.integrate.cumtrapz(y, initial=1)\n";
    let d_int = scipy_rule("removed-in-scipy", bad_int);
    assert_eq!(d_int.len(), 2);
    assert!(d_int.iter().all(|d| d.fix.is_none()));

    // 4. TYPE_CHECKING numpy import is not reused as unconditional np.
    let tc = "from typing import TYPE_CHECKING\nimport scipy\nif TYPE_CHECKING:\n    import numpy as np\nx = scipy.pi\n";
    let d_tc = scipy_rule("removed-in-scipy", tc);
    assert_eq!(d_tc.len(), 1);
    assert!(d_tc[0].fix.is_none());

    // 5. return(spatial.tsearch)(tri, xi) keeps token boundary.
    let tsearch =
        "from scipy import spatial\ndef f(tri, xi):\n    return(spatial.tsearch)(tri, xi)\n";
    let d_ts = scipy_rule("deprecated-in-scipy", tsearch);
    assert_eq!(d_ts.len(), 1);
    let (fixed_ts, _) = apply_fixes(tsearch, &d_ts, false);
    assert!(fixed_ts.contains("return tri.find_simplex(xi)"));
}

fn scipy_rewrite(rule: &str, imports: &str, before: &str, after: &str) {
    let source = format!("{imports}\n{before}");
    let diagnostics = scipy_rule(rule, &source);
    assert_eq!(diagnostics.len(), 1, "{source}");
    let (fixed, count) = apply_fixes(&source, &diagnostics, true);
    assert_eq!(count, 1, "{source}");
    assert_eq!(fixed, format!("{imports}\n{after}"));
    assert!(scipy_rule(rule, &fixed).is_empty(), "{fixed}");
}

#[test]
fn legacy_signal_methods_and_alias() {
    scipy_rewrite(
        "legacy-signal",
        "from scipy import signal",
        "w, h = signal.sosfreqz(sos, worN=512)",
        "w, h = signal.freqz_sos(sos, worN=512)",
    );
    let source = "
import scipy.signal as s
from scipy.signal import istft as inverse, sosfreqz
inverse(x)
s.check_COLA(w, n, k)
s.spectrogram(x)
sosfreqz(x)
def local(s):
    s.stft(x)
";
    let hits = scipy_rule("legacy-signal", source);
    assert_eq!(hits.len(), 3);
    assert!(hits.iter().all(|d| d.fix.is_none()));
    assert_eq!(&source[hits[1].range], "s.check_COLA(w, n, k)");
    assert_eq!(
        hits[1].message,
        "signal.check_COLA is legacy. For a constant dual-window check, see scipy.signal.closest_STFT_dual_window with hop = nperseg - noverlap and a rectangular target. There is no direct ShortTimeFFT method."
    );
    assert!(
        hits[0]
            .message
            .contains("corresponding method of ShortTimeFFT")
    );
    assert!(
        hits[2]
            .message
            .contains("corresponding method of ShortTimeFFT")
    );
}

#[test]
fn legacy_signal_cola_aliases_and_shadowing() {
    let source = "from scipy import signal as s
from scipy.signal import check_COLA as check
ok = s.check_COLA('hann', 12, 6)
check(w, n, k)
s.closest_STFT_dual_window(w, hop, target, scaled=True)
s.check_NOLA(w, n, k)
reference = s.check_COLA
def local(s, check):
    s.check_COLA(w, n, k)
    check(w, n, k)
";
    let hits = scipy_rule("legacy-signal", source);
    assert_eq!(hits.len(), 2);
    assert_eq!(
        hits.iter().map(|d| &source[d.range]).collect::<Vec<_>>(),
        ["s.check_COLA('hann', 12, 6)", "check(w, n, k)"]
    );
    assert!(hits.iter().all(|d| d.fix.is_none()));
    assert_eq!(apply_fixes(source, &hits, false), (source.to_string(), 0));
    assert_eq!(apply_fixes(source, &hits, true), (source.to_string(), 0));
    let ambiguous = "from scipy import signal as s\ns = other\ns.check_COLA(w, n, k)\n";
    assert!(scipy_rule("legacy-signal", ambiguous).is_empty());
}

#[test]
fn log_distribution_methods_use_separate_measured_lists() {
    let imports = "import numpy as np\nfrom scipy import stats\nfrom scipy.stats import t";
    for (before, after) in [
        (
            "ll = np.log(stats.norm.pdf(resid, scale=sigma)).sum()",
            "ll = stats.norm.logpdf(resid, scale=sigma).sum()",
        ),
        ("np.log(t(3).cdf(x))", "t(3).logcdf(x)"),
        ("np.log(stats.f.sf(x, a, b))", "stats.f.logsf(x, a, b)"),
    ] {
        scipy_rewrite("log-of-dist-method", imports, before, after);
    }
    let skipped = format!(
        "{imports}\nnp.log(stats.binom.pmf(k,n,p))\nnp.log(stats.f.cdf(x,a,b))\nnp.log(stats.beta.sf(x,a,b))\ndef local(stats): return np.log(stats.norm.pdf(x))"
    );
    assert!(scipy_rule("log-of-dist-method", &skipped).is_empty());
}

#[test]
fn log_scipy_det_accepts_both_absolute_value_forms() {
    let imports = "import numpy as np\nfrom scipy import linalg\nfrom scipy.linalg import det";
    for before in [
        "logdet = np.log(linalg.det(cov))",
        "logdet = np.log(abs(det(cov)))",
        "logdet = np.log(np.abs(det(cov)))",
    ] {
        scipy_rewrite(
            "log-of-scipy-det",
            imports,
            before,
            "logdet = np.linalg.slogdet(cov)[1]",
        );
    }
    let skipped = format!(
        "{imports}\nnp.log(np.linalg.det(cov))\nnp.log(det(cov, check_finite=False))\ndef local(abs): return np.log(abs(det(cov)))"
    );
    assert!(scipy_rule("log-of-scipy-det", &skipped).is_empty());
}

#[test]
fn log_special_preserves_arguments_and_checks_direct_imports() {
    let imports = "import numpy as np\nfrom scipy import special\nfrom scipy.special import factorial, gammaln, expit, gamma";
    for (before, after) in [
        (
            "loglike = np.log(special.ndtr(q * xb)).sum()",
            "loglike = special.log_ndtr(q * xb).sum()",
        ),
        ("np.log(special.gamma(x))", "special.gammaln(x)"),
        (
            "np.log(special.factorial(n - 1))",
            "special.gammaln(n - 1 + 1)",
        ),
        ("np.log(special.beta(a, b))", "special.betaln(a, b)"),
        ("np.log(special.expit(x))", "special.log_expit(x)"),
        (
            "np.log(special.softmax(x, axis=0))",
            "special.log_softmax(x, axis=0)",
        ),
        ("np.log(gamma(x))", "gammaln(x)"),
        ("np.log(factorial(n))", "gammaln(n + 1)"),
    ] {
        scipy_rewrite("log-of-special", imports, before, after);
    }
    let source = format!(
        "{imports}\nnp.log(expit(x))\nnp.log(factorial(n << 2))\nnp.log(special.factorial(n, exact=True))"
    );
    let hits = scipy_rule("log-of-special", &source);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());
}

#[test]
fn minimize_option_forms_and_solver_groups() {
    let imports = "from scipy.optimize import minimize";
    scipy_rewrite(
        "minimize-unknown-option",
        imports,
        r#"res = minimize(f, x0, method="L-BFGS-B", options={"disp": True, "maxiter": 200})"#,
        r#"res = minimize(f, x0, method="L-BFGS-B", options={"maxiter": 200})"#,
    );
    for (method, invalid, valid) in [
        ("Nelder-Mead", "xtol", "xatol"),
        ("POWELL", "gtol", "direc"),
        ("cg", "xrtol", "norm"),
        ("bfgs", "maxfun", "hess_inv0"),
        ("newton-CG", "gtol", "xtol"),
        ("L-BFGS-B", "iprint", "maxcor"),
        ("tnc", "maxiter", "maxCGit"),
        ("cobyla", "scale", "tol"),
        ("cobyqa", "tol", "scale"),
        ("SLSQP", "gtol", "iprint"),
        ("trust-constr", "ftol", "verbose"),
        ("dogleg", "ftol", "eta"),
    ] {
        let source = format!(
            "{imports}\nminimize(f,x,method='{method}',options=dict({valid}=1, {invalid}=2, typo=3))"
        );
        let hits = scipy_rule("minimize-unknown-option", &source);
        assert_eq!(hits.len(), 1, "{source}");
        assert_eq!(&source[hits[0].range], format!("{invalid}=2"));
        assert_eq!(
            hits[0].severity == Severity::Error,
            method == "trust-constr"
        );
        assert_eq!(
            apply_fixes(&source, &hits, true).0,
            source.replace(&format!(", {invalid}=2"), "")
        );
    }
    scipy_rewrite(
        "minimize-unknown-option",
        imports,
        "minimize(f,x,method='BFGS',options={'gtol': (g), 'maxfun': (f()),})",
        "minimize(f,x,method='BFGS',options={'gtol': (g),})",
    );
}

#[test]
fn minimize_unused_argument_deletes_only_ignored_keywords() {
    let imports = "from scipy.optimize import minimize";
    for (method, argument) in [
        ("Nelder-Mead", "jac=g"),
        ("bfgs", "hess=h"),
        ("dogleg", "hessp=m"),
        ("L-BFGS-B", "constraints=c"),
        ("CG", "bounds=b"),
    ] {
        let prefix = format!("minimize(f, x, method='{method}'");
        scipy_rewrite(
            "minimize-unused-argument",
            imports,
            &format!("{prefix}, {argument})"),
            &format!("{prefix})"),
        );
    }
    let source =
        format!("{imports}\nres = minimize(f, x0, method='BFGS', jac=grad, bounds=[(0, 1)] * n)");
    assert_eq!(scipy_rule("minimize-unused-argument", &source).len(), 1);
    assert!(
        scipy_rule(
            "minimize-unused-argument",
            &source.replace("BFGS", "L-BFGS-B")
        )
        .is_empty()
    );
    let skipped = format!(
        "{imports}\nminimize(f,x,method='powell',jac=False,hess=None,hessp=(),constraints=[])\nminimize(f,x,method='cg',bounds={{}})\nminimize(f,x,method=m,hess=h)"
    );
    assert!(scipy_rule("minimize-unused-argument", &skipped).is_empty());
}

#[test]
fn normal_mad_direct_and_named_scales() {
    let imports = "from scipy.stats import median_abs_deviation, norm";
    for before in [
        "scale = 1.4826 * median_abs_deviation(x)",
        "scale = median_abs_deviation(x) * 1.482602",
        "scale = median_abs_deviation(x) / norm.ppf(0.75)",
    ] {
        scipy_rewrite(
            "normal-consistent-mad",
            imports,
            before,
            r#"scale = median_abs_deviation(x, scale="normal")"#,
        );
    }
    scipy_rewrite(
        "normal-consistent-mad",
        imports,
        "1.4826 * median_abs_deviation(x, axis=1,)",
        r#"median_abs_deviation(x, axis=1, scale="normal",)"#,
    );
    let source = format!(
        "{imports}\nK = 1 / norm.ppf(0.75)\ndef f(x):\n    mad = median_abs_deviation(x)\n    return K * mad\n1.4826 * median_abs_deviation(x, scale=2)\ndef g(x, K):\n    mad = median_abs_deviation(x)\n    return K * mad"
    );
    let hits = scipy_rule("normal-consistent-mad", &source);
    assert_eq!(hits.len(), 1);
    assert_eq!(&source[hits[0].range], "K * mad");
    assert!(hits[0].fix.is_none());
}

#[test]
fn per_value_array_rewrites_and_manual_variants() {
    let imports = "import numpy as np\nfrom scipy import stats, special\nfrom scipy.stats import norm, scoreatpercentile\nfrom scipy.special import gammaln";
    scipy_rewrite(
        "per-value-scipy-call",
        imports,
        "p = np.array([stats.norm.cdf(v) for v in x])",
        "p = stats.norm.cdf(np.asarray(x))",
    );
    scipy_rewrite(
        "per-value-scipy-call",
        imports,
        "np.array([special.erf(t) for t in values])",
        "special.erf(np.asarray(values))",
    );
    let source = format!(
        "{imports}
sum(gammaln(v) for v in x)
[norm.sf(v, scale=2) for v in x]
[norm(loc=m).cdf(z) for m in means]
[scoreatpercentile(x, p) for p in ps]
[special.erf(t) for t in x if t]
[special.erf(t) for t in x for j in y]
[stats.norm.pdf(x) for t in y]
[special.logsumexp(t) for t in x]
[scoreatpercentile(x, 50) for x in rows]"
    );
    let hits = scipy_rule("per-value-scipy-call", &source);
    assert_eq!(hits.len(), 4);
    assert!(hits.iter().all(|d| d.fix.is_none()));
}

#[test]
fn inverse_tails_keep_remaining_arguments_and_precedence() {
    let imports = "from scipy import stats, special\nfrom scipy.special import ndtri";
    for (before, after) in [
        (
            "crit = stats.norm.ppf(1 - alpha / 2)",
            "crit = stats.norm.isf(alpha / 2)",
        ),
        (
            "stats.t.ppf(1 - (p + q), 10, loc=mu)",
            "stats.t.isf((p + q), 10, loc=mu)",
        ),
        ("stats.beta.isf(1 - p, a, b)", "stats.beta.ppf(p, a, b)"),
        ("stats.f(a,b).isf(1.0 - 1e-07)", "stats.f(a,b).ppf(1e-07)"),
        ("ndtri(1. - p) ** 2", "(-ndtri(p)) ** 2"),
        ("special.ndtri(1 - 1E-20)", "(-special.ndtri(1E-20))"),
    ] {
        scipy_rewrite("ppf-of-complement", imports, before, after);
    }
    let source = format!(
        "{imports}\nstats.norm.ppf(1 - 0.05)\nstats.f.ppf(1 - p, a,b)\nstats.pareto.isf(1 - p, x)\nstats.binom.ppf(1 - p,n,k)\nndtri(1 - 1e-6)"
    );
    assert!(scipy_rule("ppf-of-complement", &source).is_empty());
}

#[test]
fn query_per_point_batches_array_only_and_requires_local_tree() {
    let imports = "import numpy as np\nfrom scipy.spatial import KDTree\ndef nearest_points(points, queries):\n    tree = KDTree(points)";
    scipy_rewrite(
        "query-per-point",
        imports,
        "    return np.array([tree.query(q)[1] for q in queries])",
        "    return tree.query(queries)[1]",
    );
    let source = format!(
        "{imports}
    ranking = [tree.query(q)[1] for q in queries]
    for i, q in enumerate(queries):
        save(tree.query(q, k=1))
    return (tree.query(queries[j]) for j in indices)"
    );
    let hits = scipy_rule("query-per-point", &source);
    assert_eq!(hits.len(), 3);
    assert!(hits.iter().all(|d| d.fix.is_none()));
    let skipped = format!(
        "{imports}
    def nested():
        return [tree.query(q) for q in queries]
    return [tree.query(fixed) for q in queries]
def other(tree, queries):
    return [tree.query(q) for q in queries]"
    );
    assert!(scipy_rule("query-per-point", &skipped).is_empty());
}

#[test]
fn scipy_rewrites_preserve_multiline_expressions() {
    let imports = "import numpy as np\nimport scipy as sp\nfrom scipy import stats, special";
    for (rule, before, after) in [
        (
            "log-of-dist-method",
            "np.log(stats.norm\n    .pdf(x))",
            "(stats.norm\n    .logpdf(x))",
        ),
        (
            "log-of-special",
            "np.log(sp\n    .special.gamma(x))",
            "(sp\n    .special.gammaln(x))",
        ),
        (
            "normal-consistent-mad",
            "1.4826 * (stats\n    .median_abs_deviation(x))",
            "(stats\n    .median_abs_deviation(x, scale=\"normal\"))",
        ),
        (
            "per-value-scipy-call",
            "np.array([special\n    .erf(v) for v in x])",
            "(special\n    .erf(np.asarray(x)))",
        ),
    ] {
        scipy_rewrite(rule, imports, before, after);
    }
    scipy_rewrite(
        "query-per-point",
        "import numpy as np\nfrom scipy.spatial import KDTree\ndef f(x, y):\n    tree = KDTree(x)",
        "    return np.array([tree.query(q)\n        [0] for q in y])",
        "    return (tree.query(y)\n        [0])",
    );
}

fn assert_rng_keyword_hits(source: &str, expected: &[(&str, &str)]) {
    let hits = scipy_rule("rng-keyword", source);
    assert_eq!(
        hits.len(),
        expected.len(),
        "source:\n{source}\nhits: {hits:?}"
    );
    for (hit, &(slice, msg)) in hits.iter().zip(expected) {
        assert_eq!(hit.severity, Severity::Warning);
        assert_eq!(&source[hit.range], slice);
        assert_eq!(hit.message, msg);
        assert!(hit.fix.is_none());
    }
    assert_eq!(apply_fixes(source, &hits, false), (source.to_string(), 0));
    assert_eq!(apply_fixes(source, &hits, true), (source.to_string(), 0));
}

#[test]
fn rng_keyword_examples_and_guards() {
    let sobol_msg = "qmc.Sobol accepts rng= for new code. Keep seed= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.";
    let svds_msg = "svds accepts rng= for new code. Keep random_state= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.";
    let boot_msg = "stats.bootstrap accepts rng= for new code. Keep random_state= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.";
    let both_seed_msg = "Both seed= and rng= are present. Choose the stream you intend; do not rename seed= to a second rng=.";
    let both_rs_msg = "Both random_state= and rng= are present. Choose the stream you intend; do not rename random_state= to a second rng=.";

    let examples = "\
import numpy as np
from scipy import stats
from scipy.stats import qmc
from scipy.sparse.linalg import svds
engine = qmc.Sobol(d=2, seed=0)
U, s, Vt = svds(A, k=3, random_state=0)
qmc.Sobol(1, seed=42).random(2)
stats.bootstrap((x,), np.mean, random_state=seed)
qmc.Sobol(2, seed = np.random.default_rng(42))
qmc.Sobol(2, seed=None)
qmc.Sobol(2, seed=np.random.RandomState(42))
stats.bootstrap((x,), np.mean, random_state=None)
stats.bootstrap((x,), np.mean, random_state=np.random.RandomState(42))
stats.bootstrap((x,), np.mean, random_state=np.random.default_rng(42))
qmc.Sobol(2, seed=42, **opts)
qmc.Sobol(2, **opts)
qmc.Sobol(2, True, 42)
class Child(qmc.Sobol):
    def __init__(self, d, *, seed=None):
        super().__init__(d, seed=seed)
Child(1, seed=42)
";
    assert_rng_keyword_hits(
        examples,
        &[
            ("seed=0", sobol_msg),
            ("random_state=0", svds_msg),
            ("seed=42", sobol_msg),
            ("random_state=seed", boot_msg),
            ("seed = np.random.default_rng(42)", sobol_msg),
            ("seed=None", sobol_msg),
            ("seed=np.random.RandomState(42)", sobol_msg),
            ("random_state=None", boot_msg),
            ("random_state=np.random.RandomState(42)", boot_msg),
            ("random_state=np.random.default_rng(42)", boot_msg),
            ("seed=42", sobol_msg),
        ],
    );

    let guarded = "\
import scipy as sp
from scipy.stats import PermutationMethod as method
method(random_state = 1)
sp.stats.qmc.Halton(d=2, seed=0, rng=r)
sp.stats.bootstrap((x,), f, random_state=0, rng=r)
sp.stats.qmc.Halton(d=2, random_state=0)
sp.stats.bootstrap((x,), f, seed=0)
if sp_base_version < minimum:
    sp.optimize.check_grad(f, g, x, seed=0)
method(random_state=0) if NumpyVersion(v) < minimum else method(rng=0)
def f(method):
    method(random_state=0)
";
    assert_rng_keyword_hits(
        guarded,
        &[
            (
                "random_state = 1",
                "method accepts rng= for new code. Keep random_state= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.",
            ),
            ("seed=0", both_seed_msg),
            ("random_state=0", both_rs_msg),
        ],
    );
}

#[test]
fn rng_keyword_aliased_and_full_pack() {
    let sobol_msg = "qmc.Sobol accepts rng= for new code. Keep seed= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.";
    let rand_arr_msg = "s.random_array accepts rng= for new code. Keep random_state= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.";
    let both_seed_msg = "Both seed= and rng= are present. Choose the stream you intend; do not rename seed= to a second rng=.";
    let aliased = "\
from scipy import sparse as s
from scipy.stats import qmc
s.random_array((rows, cols), density=.05, random_state=rng, format='csc')
s.random_array((3, 3), random_state=42)
qmc.Sobol(d=2, seed = 0)
qmc.Halton(d=2, seed=0, rng=r)
s.random_array((3, 3), rng=rng)
qmc.Halton(d=2, random_state=0)
if sp_base_version < minimum:
    qmc.Sobol(d=2, seed=0)
def shadow(s, qmc):
    s.random_array((3, 3), random_state=0)
    qmc.Sobol(d=2, seed=0)
";
    assert_rng_keyword_hits(
        aliased,
        &[
            ("random_state=rng", rand_arr_msg),
            ("random_state=42", rand_arr_msg),
            ("seed = 0", sobol_msg),
            ("seed=0", both_seed_msg),
        ],
    );

    let pack_rules =
        RuleSet::from_selectors(&["scipy".into()], &[]).expect("registered SciPy pack");
    let pack_result = xpx::check_source(aliased, Path::new("sample.py"), &pack_rules);
    assert!(pack_result.syntax_error.is_none());
    let pack_hits: Vec<_> = pack_result
        .diagnostics
        .iter()
        .filter(|d| d.rule.id == "scipy/rng-keyword")
        .collect();
    assert_eq!(pack_hits.len(), 4);
    assert!(pack_hits.iter().all(|d| d.fix.is_none()));
    assert_eq!(
        apply_fixes(aliased, &pack_result.diagnostics, false),
        (aliased.to_string(), 0)
    );
    assert_eq!(
        apply_fixes(aliased, &pack_result.diagnostics, true),
        (aliased.to_string(), 0)
    );
}

#[test]
fn rng_keyword_binding_invalidation() {
    let clean_module = "\
from scipy import stats
stats.qmc.Sobol(1, seed=42)
def with_shadowed_builtins(set, frozenset, list, format):
    return stats.qmc.Sobol(1, seed=7)
";
    let stats_msg = "stats.qmc.Sobol accepts rng= for new code. Keep seed= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.";
    assert_rng_keyword_hits(
        clean_module,
        &[("seed=42", stats_msg), ("seed=7", stats_msg)],
    );

    let clean_alias = "\
from scipy.stats.qmc import Sobol as make_sobol
make_sobol(1, seed=42)
";
    assert_rng_keyword_hits(
        clean_alias,
        &[(
            "seed=42",
            "make_sobol accepts rng= for new code. Keep seed= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState.",
        )],
    );

    let invalidated_modules = [
        "from scipy import stats\nfrom m import *\nstats.qmc.Sobol(1, seed=42)\n",
        "from scipy import stats\ndef run(stats):\n    stats.qmc.Sobol(1, seed=42)\n",
        "if cond:\n    from other import stats\nelse:\n    from scipy import stats\nstats.qmc.Sobol(1, seed=42)\n",
        "if cond:\n    from scipy import stats\nelse:\n    from other import stats\nstats.qmc.Sobol(1, seed=42)\n",
        "from scipy import stats\ndef rebind():\n    global stats\n    stats = other\nstats.qmc.Sobol(1, seed=42)\n",
        "def outer():\n    from scipy import stats\n    def inner():\n        nonlocal stats\n        stats = other\n    stats.qmc.Sobol(1, seed=42)\n",
        "from scipy.stats.qmc import Sobol as make_sobol\nfrom m import *\nmake_sobol(1, seed=42)\n",
        "from scipy.stats.qmc import Sobol as make_sobol\ndef run(make_sobol):\n    make_sobol(1, seed=42)\n",
        "if cond:\n    from other import Sobol as make_sobol\nelse:\n    from scipy.stats.qmc import Sobol as make_sobol\nmake_sobol(1, seed=42)\n",
        "from scipy.stats.qmc import Sobol as make_sobol\ndef rebind():\n    global make_sobol\n    make_sobol = other\nmake_sobol(1, seed=42)\n",
        "def outer():\n    from scipy.stats.qmc import Sobol as make_sobol\n    def inner():\n        nonlocal make_sobol\n        make_sobol = other\n    make_sobol(1, seed=42)\n",
    ];
    for source in invalidated_modules {
        assert_rng_keyword_hits(source, &[]);
    }
}

#[test]
fn rng_keyword_lookalike_objects_and_stdlib_negatives() {
    let negative_modules = [
        "\
from scipy import stats
a = {1} | {2}
b = frozenset({1}) & frozenset({2})
c = flags & 4
table = {'Sobol': factory}
table['Sobol'](1, seed=42)
def factories(set, frozenset, list, format):
    set(seed=1)
    frozenset(random_state=2)
    list(seed=3)
    format(random_state=4)
",
        "\
from scipy import stats
class UserQmc:
    def Sobol(self, d, seed=None):
        return d, seed
class UserStats:
    qmc = UserQmc()
stats = UserStats()
stats.qmc.Sobol(1, seed=42)
",
        "\
from scipy import stats as _scipy_stats
class BaseQmc:
    @staticmethod
    def Sobol(d, seed=None):
        return _scipy_stats.qmc.Sobol(d, rng=seed)
class OverrideQmc(BaseQmc):
    @staticmethod
    def Sobol(d, seed=None):
        return (d, seed)
class BaseStats:
    qmc = BaseQmc()
class OverrideStats(BaseStats):
    qmc = OverrideQmc()
OverrideQmc().Sobol(1, seed=42)
OverrideStats().qmc.Sobol(1, seed=42)
",
        "\
from scipy.spatial.transform import Rotation
class CustomRotation(Rotation):
    @classmethod
    def random(cls, num=None, random_state=None):
        return (num, random_state)
CustomRotation.random(2, random_state=9)
",
        "\
from scipy import stats as _scipy_stats
class ProxyQmc:
    def __getattr__(self, name):
        return lambda d, seed=None: (name, d, seed)
class ProxyStats:
    def __getattr__(self, name):
        return ProxyQmc()
proxy = ProxyStats()
proxy.qmc.Sobol(1, seed=42)
",
        "\
from scipy import stats as _scipy_stats
class DisabledDescriptor:
    def __get__(self, instance, owner):
        if instance is None:
            raise AttributeError('disabled')
        return lambda d, seed=None: (d, seed)
class ConditionalQmc:
    Sobol = DisabledDescriptor()
ConditionalQmc().Sobol(1, seed=42)
",
        "\
from scipy import stats
def annotated(obj: stats.qmc.Sobol):
    obj(1, seed=42)
",
    ];
    for source in negative_modules {
        assert_rng_keyword_hits(source, &[]);
    }
}

#[test]
fn row_ranks_require_matching_assignment_and_centering() {
    let source = "
from scipy.stats import rankdata, pearsonr
def corr(left, right):
    x = rankdata(left, axis=1)
    y = rankdata(right, axis=1)
    x -= x.mean(axis=1, keepdims=True)
    y -= y.mean(axis=1, keepdims=True)
    rho = np.einsum('ij,ij->i', x, y) / (np.linalg.norm(x, axis=1) * np.linalg.norm(y, axis=1))
    return pearsonr(rankdata(left, axis=1), rankdata(right, axis=1), axis=1).statistic
def other(x):
    x -= x.mean(axis=1, keepdims=True)
    z = rankdata(x)
    z -= z.mean(axis=0, keepdims=True)
    z -= x.mean(axis=1, keepdims=True)
    a = custom.rankdata(x)
    a -= a.mean(axis=1, keepdims=True)
";
    let hits = scipy_rule("row-wise-spearman", source);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|d| d.fix.is_none()));
    assert_eq!(&source[hits[0].range], "x -= x.mean(axis=1, keepdims=True)");
}

#[test]
fn solve_in_loop_reuses_sparse_and_dense_factors() {
    scipy_rewrite(
        "solve-in-loop",
        "from scipy.sparse.linalg import spsolve, splu",
        "xs = [spsolve(A, b) for b in sides]",
        "lu = splu(A.tocsc())\nxs = [lu.solve(b) for b in sides]",
    );
    scipy_rewrite(
        "solve-in-loop",
        "import scipy.linalg as la",
        "def f(A):\n    for b in sides:\n        yield la.solve(A, b)",
        "def f(A):\n    lu = la.lu_factor(A)\n    for b in sides:\n        yield la.lu_solve(lu, b)",
    );
    let source = "from scipy.sparse.linalg import spsolve\nxs = [spsolve(A, b) for b in sides]";
    let (fixed, count) = apply_fixes(source, &scipy_rule("solve-in-loop", source), true);
    assert_eq!(count, 1);
    assert!(fixed.contains("import spsolve, splu\nlu = splu(A.tocsc())"));
}

#[test]
fn solve_in_loop_rejects_changing_matrices() {
    let source = "
from scipy import linalg
from scipy.linalg import solve
for i in indices:
    A[i] = i
    linalg.solve(A,b)
    linalg.solve(B,b)
    B += C
[linalg.solve(A,b) for A,b in pairs]
[solve(A,b) for b in sides]
[linalg.solve(self.A,b) for b in sides]
while ready:
    linalg.solve(A,b,assume_a='pos')
";
    let hits = scipy_rule("solve-in-loop", source);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|d| d.fix.is_none()));
}

#[test]
fn sparse_inverse_uses_only_available_solvers() {
    scipy_rewrite(
        "sparse-inv-then-multiply",
        "from scipy.sparse import linalg as spla",
        "x = spla.inv(A) @ b",
        "x = spla.spsolve(A, b)",
    );
    scipy_rewrite(
        "sparse-inv-then-multiply",
        "from scipy.sparse.linalg import inv, spsolve",
        "x = inv(A).dot((b + c))",
        "x = spsolve(A, (b + c))",
    );
    let source = "
from scipy.sparse.linalg import inv
import scipy as sp
inv(A) @ b
sp.linalg.inv(A) @ b
sp.sparse.linalg.inv(A).dot(b, out=c)
sp.sparse.linalg.inv(A) @ (b # keep
    + c)
";
    let hits = scipy_rule("sparse-inv-then-multiply", source);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());
}

const SPARSE_WRAPPER: &str = "redundant-sparse-array-wrapper";

#[test]
fn redundant_sparse_array_wrapper_reports_only_the_outer_call_without_edits() {
    let source = "\
from scipy import sparse as s
from scipy.sparse import csr_array as wrap, kron as product, eye_array as identity

def blocks(a, n, set, frozenset, list, format):
    eye = identity(n, format='csr')
    return wrap(product(eye, a, format='csr'))
x = s.csc_array(s.kron(a, s.diags_array([1.0, 2.0]), format='csc'))
y = s.csr_array(s.tril(s.csc_array(a), format='csr'))
z = s.csc_array(s.triu(s.csr_array(a), format='csc'))
";
    let expected = [
        (
            "wrap(product(eye, a, format='csr'))",
            "On SciPy 1.18, kron with this sparse array and format='csr' already returns a CSR array. Drop the outer csr_array call unless you need it for typing.",
        ),
        (
            "s.csc_array(s.kron(a, s.diags_array([1.0, 2.0]), format='csc'))",
            "On SciPy 1.18, kron with this sparse array and format='csc' already returns a CSC array. Drop the outer csc_array call unless you need it for typing.",
        ),
        (
            "s.csr_array(s.tril(s.csc_array(a), format='csr'))",
            "On SciPy 1.18, tril with this sparse array and format='csr' already returns a CSR array. Drop the outer csr_array call unless you need it for typing.",
        ),
        (
            "s.csc_array(s.triu(s.csr_array(a), format='csc'))",
            "On SciPy 1.18, triu with this sparse array and format='csc' already returns a CSC array. Drop the outer csc_array call unless you need it for typing.",
        ),
    ];
    let hits = scipy_rule(SPARSE_WRAPPER, source);
    assert_eq!(hits.len(), expected.len());
    for (hit, (slice, message)) in hits.iter().zip(expected) {
        assert_eq!(&source[hit.range], slice);
        assert_eq!(hit.message, message);
        assert_eq!(hit.severity, Severity::Hint);
        assert!(hit.fix.is_none());
    }
    for include_unsafe in [false, true] {
        assert_eq!(
            apply_fixes(source, &hits, include_unsafe),
            (source.into(), 0)
        );
    }
    let pack = RuleSet::from_selectors(&["scipy".into()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("sample.py"), &pack);
    assert_eq!(result.diagnostics.len(), expected.len());
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.rule.name == SPARSE_WRAPPER)
    );
    assert!(scipy_rule("sparse-matrix-api", source).is_empty());
}

#[test]
fn redundant_sparse_array_wrapper_requires_matching_format_and_array_family() {
    for operand in [
        "s.eye_array(n)",
        "s.diags_array(d)",
        "s.csc_array(a)",
        "s.csr_array(a)",
    ] {
        let source =
            format!("import scipy.sparse as s\ns.csr_array(s.kron(x, {operand}, format='csr'))");
        assert_eq!(scipy_rule(SPARSE_WRAPPER, &source).len(), 1, "{source}");
    }
    let source = "\
from scipy import sparse as s
s.csr_array(s.kron(s.eye_array(3), a, format='csr'), copy=True)
s.csr_array(s.kron(s.eye_array(3), a, format='csr'), shape=(3, 3))
s.csr_array(s.kron(s.eye_array(3), a, format='csr'), dtype=float)
s.csr_array(s.kron(s.eye_array(3), a, format='csr'), maxprint=1)
s.csr_array(s.kron(s.eye_array(3), a, format='csr'), (3, 3))
s.csr_array(s.kron(s.eye_array(3), a, format='csr'), **kwargs)
s.csr_array(s.kron(s.eye_array(3), a, format='csr', **kwargs))
s.csr_array(s.kron(s.eye_array(3), *args, format='csr'))
s.csr_array(s.kron(s.eye_array(*args), a, format='csr'))
s.csr_array(s.kron(s.eye_array(3), a, 'csr'))
s.csr_array(s.kron(s.eye_array(3), a))
s.csr_array(s.kron(s.eye_array(3), a, format=fmt))
s.csr_array(s.kron(s.eye_array(3), a, format='c' 'sr'))
s.csr_array(s.kron(s.eye_array(3), a, format='csc'))
s.csr_array(s.kron(a, b, format='csr'))
s.csr_array(s.kron(s.eye(3), s.csr_matrix(a), format='csr'))
s.csr_array(s.kron(s.block_array(blocks), a, format='csr'))
s.csr_array(s.vstack([s.eye_array(3)], format='csr'))
s.csr_array(s.triu(s.eye_array(3), format='csr'))
s.csr_array(s.triu(s.csr_array(a), 1, format='csr'))
s.csr_array(s.tril(s.csr_array(a), k=0, format='csr'))
s.csr_array(s.tril(s.csr_array(a, **kwargs), format='csr'))
if scipy_version >= (1, 18):
    s.csr_array(s.kron(s.eye_array(3), a, format='csr'))
try:
    s.csr_array(s.triu(s.csr_array(a), format='csr'))
except AttributeError:
    pass
";
    assert!(scipy_rule(SPARSE_WRAPPER, source).is_empty());
}

#[test]
fn redundant_sparse_array_wrapper_requires_one_earlier_local_eye_assignment() {
    let source = "\
from scipy import sparse as s
eye = s.eye_array(2)
def use_global(a):
    return s.csr_array(s.kron(eye, a, format='csr'))
def parameter(eye: s.csr_array):
    return s.csr_array(s.kron(eye, a, format='csr'))
def outer():
    eye = s.eye_array(2)
    def inner():
        return s.csr_array(s.kron(eye, a, format='csr'))
    return inner
def mutable():
    eye = s.eye_array(2)
    def replace():
        nonlocal eye
        eye = other
    return s.csr_array(s.kron(eye, a, format='csr'))
def build():
    s.csr_array(s.kron(eye, a, format='csr'))
    eye = s.eye_array(2)
    alias = eye
    s.csr_array(s.kron(alias, a, format='csr'))
    x = s.csr_array(a)
    s.csr_array(s.triu(x, format='csr'))
    s.csr_array(s.kron(x, a, format='csr'))
    y: s.csr_array
    s.csr_array(s.kron(y, a, format='csr'))
    z = s.eye_array(**kwargs)
    s.csr_array(s.kron(z, a, format='csr'))
    mixed = other
    mixed = s.eye_array(2)
    s.csr_array(s.kron(mixed, a, format='csr'))
    repeated = s.eye_array(2)
    s.csr_array(s.kron(repeated, a, format='csr'))
    repeated = s.eye_array(3)
";
    let hits = scipy_rule(SPARSE_WRAPPER, source);
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn redundant_sparse_array_wrapper_checks_each_import_in_isolation() {
    let direct = "sparse.csr_array(sparse.kron(a, sparse.eye_array(3), format='csr'))";
    let aliased = "wrap(product(a, identity(3), format='csr'))";
    for (imports, expr, names) in [
        ("from scipy import sparse", direct, &["sparse"][..]),
        (
            "from scipy.sparse import csr_array as wrap, kron as product, eye_array as identity",
            aliased,
            &["wrap", "product", "identity"][..],
        ),
    ] {
        let positive = format!("{imports}\n{expr}");
        assert_eq!(scipy_rule(SPARSE_WRAPPER, &positive).len(), 1);
        let star = format!("{imports}\nfrom compat import *\n{expr}");
        assert!(scipy_rule(SPARSE_WRAPPER, &star).is_empty());
        for name in names {
            for source in [
                format!("{imports}\ndef f({name}):\n    return {expr}"),
                format!("if cond:\n    from other import {name}\nelse:\n    {imports}\n{expr}"),
                format!("{imports}\ndef rebind():\n    global {name}\n    {name} = other\n{expr}"),
                format!(
                    "def f():\n    {imports}\n    def rebind():\n        nonlocal {name}\n        {name} = other\n    return {expr}"
                ),
            ] {
                assert!(scipy_rule(SPARSE_WRAPPER, &source).is_empty(), "{source}");
            }
        }
    }
}

#[test]
fn redundant_sparse_array_wrapper_ignores_lookalikes_and_subclasses() {
    for body in [
        "\
class CustomCSR(s.csr_array):
    def __init__(self, value):
        super().__init__(value)
        self.marker = True
CustomCSR(s.kron(a, s.eye_array(2), format='csr'))
s.csr_array(s.kron(a, CustomCSR(b), format='csr'))
s.csr_array(s.triu(CustomCSR(b), format='csr'))",
        "\
class Base:
    csr_array = s.csr_array
    kron = staticmethod(s.kron)
    eye_array = staticmethod(s.eye_array)
class Custom(Base):
    def csr_array(self, value): return value
    def kron(self, a, b, format): return a
    def eye_array(self, n): return n
sparse = Custom()
sparse.csr_array(s.kron(a, s.eye_array(3), format='csr'))
s.csr_array(sparse.kron(a, s.eye_array(3), format='csr'))
s.csr_array(s.kron(a, sparse.eye_array(3), format='csr'))
s.csr_array(s.triu(sparse.csr_array(a), format='csr'))",
        "\
class Proxy:
    def __getattr__(self, name): return getattr(s, name)
s.csr_array(Proxy().tril(s.csr_array(a), format='csr'))",
        "\
class Disabled:
    def __get__(self, instance, owner): raise AttributeError
class Conditional:
    csr_array = Disabled()
Conditional().csr_array(s.kron(a, s.eye_array(2), format='csr'))",
        "\
def f(set, frozenset, list, format):
    return s.csr_array(s.kron(set(a), frozenset(b), format='csr')), s.csr_array(s.kron(list(a), format(b), format='csr'))
s.csr_array(s.kron({1} | {2}, frozenset({1}) & frozenset({2}), format='csr'))
s.csr_array(s.kron(flags & 4, factories['eye_array'](2), format='csr'))",
    ] {
        let source = format!("from scipy import sparse as s\n{body}");
        assert!(scipy_rule(SPARSE_WRAPPER, &source).is_empty(), "{source}");
    }
}

#[test]
fn sparse_matrix_rewrites_only_qualified_constructors() {
    scipy_rewrite(
        "sparse-matrix-api",
        "from scipy import sparse",
        "X = sparse.csr_matrix(X)",
        "X = sparse.csr_array(X)",
    );
    let source = "
from scipy import sparse
from scipy.sparse import coo_matrix, random as random_sparse
I = sparse.eye(n)
I = sparse.eye_array(n)
coo_matrix(X)
sparse.spdiags(data, d, n, n)
sparse.bmat(blocks)
random_sparse(3, 3)
(sparse.bsr_matrix(d), sparse.bsr_array(d))
{'a': sparse.csr_matrix(d), 'b': sparse.csr_array(d)}
if other:
    pass
elif want_matrix:
    sparse.dia_matrix(d)
def intentional(sparray):
    return sparse.csc_matrix(d)
";
    let hits = scipy_rule("sparse-matrix-api", source);
    assert_eq!(hits.len(), 4);
    assert!(hits.iter().all(|d| d.fix.is_none()));
    for (hit, name) in hits
        .iter()
        .zip(["eye_array", "coo_array", "dia_array", "block_array"])
    {
        assert!(hit.message.contains(name));
    }
}

#[test]
fn special_complements_preserve_signs_and_grouping() {
    let imports = "from scipy import special\nfrom scipy.special import erf, erfc, expit";
    for (before, after) in [
        (
            "cdf = 0.5 * (1 + special.erf(x / np.sqrt(2)))",
            "cdf = 0.5 * special.erfc(-x / np.sqrt(2))",
        ),
        ("special.erf((x + y)) + 1.0", "special.erfc(-(x + y))"),
        ("1 - special.gammaincc(a, x)", "special.gammainc(a, x)"),
        ("1. - special.betainc(a, b, x)", "special.betaincc(a, b, x)"),
        ("1 - expit(x * 10)", "expit(-x * 10)"),
        ("1.0 - erfc(x)", "erf(x)"),
        ("1 - special.ndtr((x - 1))", "special.ndtr(-(x - 1))"),
    ] {
        scipy_rewrite("special-complement", imports, before, after);
    }
    let source = "
from scipy import special
from scipy.special import erf
1 - erf(x)
1 + erf(x)
1 + special.erf(x - 1)
1 - special.ndtr(x - 1)
1 - special.expit(x, out=y)
1 - special.erf(x # retain
)
";
    let hits = scipy_rule("special-complement", source);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());
}

#[test]
fn column_loop_batches_only_complete_columns() {
    scipy_rewrite(
        "stats-in-column-loop",
        "import pandas as pd\nfrom scipy.stats import ttest_ind",
        "pvalues = {col: ttest_ind(a[col], b[col]).pvalue for col in features}",
        "pvalues = pd.Series(ttest_ind(a[features], b[features], axis=0, nan_policy=\"omit\").pvalue, index=features)",
    );
    scipy_rewrite(
        "stats-in-column-loop",
        "from scipy import stats",
        "[stats.pearsonr(X[:, j], y).statistic for j in range(X.shape[1])]",
        "list(stats.pearsonr(X, y[:, None], axis=0).statistic)",
    );
    scipy_rewrite(
        "stats-in-column-loop",
        "from scipy.stats import spearmanr",
        "{c: spearmanr(df[c], y).statistic for c in features}",
        "df[features].corrwith(y, method=\"spearman\")",
    );
    let source = "
import scipy.stats as s
[s.skew(df[col]) for col in df.columns]
[s.ttest_rel(a[col], b[col]).pvalue for col in predictors if good(col)]
[s.sem(df.iloc[:, j]) for j, name in enumerate(keys)]
sum(s.moment(a[c].values) for c in VarNames)
[s.pearsonr(y[i], p[i]) for _, i in folds]
[s.pearsonr(y[i], p[i]) for i in rows]
[s.somersd(X[:, j], y) for j in indices]
[s.skew(X[:, j]) for k in indices]
";
    let hits = scipy_rule("stats-in-column-loop", source);
    assert_eq!(hits.len(), 4);
    assert!(hits.iter().all(|d| d.fix.is_none()));
}

#[test]
fn ttest_constant_sample_guards_and_masked_tests() {
    let source = "
import numpy as np
from scipy import stats
from scipy.stats import ttest_rel, ttest_ind
def mean_interval(replicates, level):
    low, high = stats.ttest_1samp(replicates, 0.0).confidence_interval(level)
    return float(low), float(high)
def paired(a,b):
    if np.ptp(a - b) == 0:
        return 0
    return ttest_rel(a,b)
def quiet(a,b):
    warnings.filterwarnings('ignore')
    return ttest_ind(a,b)
def unrelated(stats):
    return stats.ttest_1samp(a,0)
stats.mstats.ttest_ind(a,b)
stats.ttest_ind_from_stats(m1,s1,n1,m2,s2,n2)
";
    let hits = scipy_rule("ttest-constant-sample", source);
    assert_eq!(hits.len(), 1);
    assert_eq!(&source[hits[0].range], "stats.ttest_1samp(replicates, 0.0)");
    assert!(hits[0].fix.is_none());
    let guarded=source.replace("    low, high =", "    if np.ptp(replicates) == 0:\n        return float(replicates[0]), float(replicates[0])\n    low, high =");
    assert!(scipy_rule("ttest-constant-sample", &guarded).is_empty());
}

#[test]
fn constant_sample_ignores_test_files() {
    let rules = RuleSet::from_selectors(&["scipy/ttest-constant-sample".into()], &[]).unwrap();
    let source = "from scipy.stats import ttest_ind\nttest_ind(a,b)";
    for path in [
        "src/tests/model.py",
        "test_model.py",
        "model_test.py",
        "sub/conftest.py",
    ] {
        assert!(
            xpx::check_source(source, Path::new(path), &rules)
                .diagnostics
                .is_empty(),
            "{path}"
        );
    }
    assert_eq!(
        xpx::check_source(source, Path::new("testing/model.py"), &rules)
            .diagnostics
            .len(),
        1
    );
}

#[test]
fn scipy_rewrites_keep_adjacent_keywords_separate() {
    scipy_rewrite(
        "special-complement",
        "from scipy import special",
        "def f(x): return(1 - special.erf(x)) * scale",
        "def f(x): return special.erfc(x) * scale",
    );
    scipy_rewrite(
        "stats-in-column-loop",
        "from scipy import stats",
        "def f(X, y): return[stats.pearsonr(X[:, j], y).statistic for j in range(X.shape[1])]",
        "def f(X, y): return list(stats.pearsonr(X, y[:, None], axis=0).statistic)",
    );
}

#[test]
fn default_that_warns_examples_and_fix_safety() {
    let source = r#"from scipy.sparse.linalg import gmres
from scipy.io import mmread, hb_read
from scipy import stats, ndimage
x, info = gmres(A, b, callback=log)
A = mmread("matrix.mtx")
result = stats.anderson(sample)
B = hb_read(path=(filename),)  # keep this
stats.anderson_ksamp(samples)
ndimage.zoom(image, 2, grid_mode=True)
ndimage.zoom(image, 2, mode='wrap', grid_mode=True)
"#;
    let diagnostics = scipy_rule("default-that-warns", source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| (
                &source[d.range],
                d.fix.as_ref().map(ruff_diagnostics::Fix::applicability)
            ))
            .collect::<Vec<_>>(),
        [
            ("callback=log", Some(Safe)),
            ("\"matrix.mtx\"", Some(Unsafe)),
            ("stats.anderson(sample)", None),
            ("path=(filename)", Some(Unsafe)),
            ("stats.anderson_ksamp(samples)", None),
            ("grid_mode=True", Some(Unsafe)),
            ("grid_mode=True", None),
        ]
    );
    assert_eq!(
        diagnostics[2].message,
        "stats.anderson without method= emits FutureWarning. Pass method='interpolate' or a scipy.stats.MonteCarloMethod instance and read result.pvalue instead of critical_values."
    );
    let (fixed, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        source.replace("callback=log", "callback=log, callback_type='legacy'")
    );
    let (all, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 4);
    assert_eq!(
        all,
        fixed
            .replace("mtx\")", "mtx\", spmatrix=True)")
            .replace("path=(filename),", "path=(filename), spmatrix=True,")
            .replacen("grid_mode=True", "grid_mode=True, mode='grid-constant'", 1)
    );
    let after = all
        .replace("anderson(sample)", "anderson(sample, method='interpolate')")
        .replace("ksamp(samples)", "ksamp(samples, variant='right')")
        .replace("mode='wrap'", "mode='grid-wrap'");
    assert!(scipy_rule("default-that-warns", &after).is_empty());
}

#[test]
fn default_that_warns_aliases_splats_and_positions() {
    let source = r#"import scipy as sp
from scipy.sparse.linalg import gmres as solve
from scipy.ndimage import zoom as resize
from scipy.io import mmread as read
solve(A, b, callback=log, **opts)
solve(A, b, callback_type='x', callback=log)
sp.stats.anderson(x, method='interpolate')
sp.stats.anderson_ksamp(samples, midrank=True)
sp.stats.anderson_ksamp(samples, False)
sp.stats.anderson_ksamp(*samples, arg)
read()
read(path, **kw)
read(path, spmatrix=False)
resize(image, 2, None, 1, 'wrap', grid_mode=True)
resize(image, 2, grid_mode=False)
resize(image, 2, grid_mode=True, mode='nearest')
resize(image, 2, grid_mode=True, **opts)
resize(image, 2, mode="constant", grid_mode=True)
def shadow(resize, read, solve):
    resize(image, 2, grid_mode=True)
    read(path)
    solve(A, b, callback=f)
"#;
    let diagnostics = scipy_rule("default-that-warns", source);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| &source[d.range])
            .collect::<Vec<_>>(),
        [
            "sp.stats.anderson_ksamp(*samples, arg)",
            "grid_mode=True",
            "grid_mode=True"
        ]
    );
    scipy_rewrite(
        "default-that-warns",
        "import scipy.io as io",
        "io.mmread((path),  # source\n)",
        "io.mmread((path), spmatrix=True,  # source\n)",
    );
    scipy_rewrite(
        "default-that-warns",
        "from scipy.sparse.linalg import gmres as solve",
        "solve(A, b, callback=(log), atol=tol)",
        "solve(A, b, callback=(log), callback_type='legacy', atol=tol)",
    );
}

#[test]
fn default_that_warns_unpacking_and_none_callback() {
    let source = r"from scipy import stats as st, ndimage as ndi
from scipy.sparse.linalg import gmres as solve
ndi.zoom(*(img, 2, None, 3, 'grid-constant'), grid_mode=True)
ndi.zoom(*args, grid_mode=True)
ndi.zoom(*args, grid_mode=True, **opts)
ndi.zoom(img, 2, None, 3, 'wrap', grid_mode=True)
ndi.zoom(*(img, 2), mode='wrap', grid_mode=True)
ndi.zoom(*(img, 2), mode='constant', grid_mode=True)
ndi.zoom(img, 2, grid_mode=True)
st.anderson(x, **{'method': 'interpolate'})
st.anderson_ksamp([x, y], **opts)
st.anderson(x)
st.anderson_ksamp([x, y])
solve(A, b, callback=None)
solve(A, b, callback=log, **opts)
solve(A, b, callback=log)
def shadow(st, ndi, solve):
    st.anderson(x)
    ndi.zoom(img, 2, grid_mode=True)
    solve(A, b, callback=log)
";
    let diagnostics = scipy_rule("default-that-warns", source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| (
                &source[d.range],
                d.fix.as_ref().map(ruff_diagnostics::Fix::applicability)
            ))
            .collect::<Vec<_>>(),
        [
            ("grid_mode=True", None),
            ("grid_mode=True", None),
            ("grid_mode=True", Some(Unsafe)),
            ("st.anderson(x)", None),
            ("st.anderson_ksamp([x, y])", None),
            ("callback=log", Some(Safe))
        ]
    );
    let (safe, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 1);
    assert_eq!(
        safe,
        source.replacen(
            "callback=log)\n",
            "callback=log, callback_type='legacy')\n",
            1
        )
    );
    let (all, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert!(all.contains("ndi.zoom(img, 2, grid_mode=True, mode='grid-constant')"));
    assert!(all.contains("ndi.zoom(*args, grid_mode=True)"));
}

#[test]
fn dense_constraint_rows_example_and_nested_builder() {
    let source = "
import numpy as np
from scipy.optimize import LinearConstraint
def constraints():
    row = np.zeros(n_var)
    row[columns] = values
    rows.append(row)
    ...
    LinearConstraint(np.asarray(rows), lower, upper)
def nested():
    def add(columns, values):
        row = np.zeros(n_var, dtype=float)
        row[columns] = values
        lower.append(0)
        rows.append(row)
    return LinearConstraint(np.asarray(rows), lower, upper)
";
    let diagnostics = scipy_rule("dense-constraint-rows", source);
    assert_eq!(diagnostics.len(), 2);
    for d in diagnostics {
        assert_eq!(&source[d.range], "rows.append(row)");
        assert_eq!(d.severity, Severity::Warning);
        assert!(d.fix.is_none());
    }
    let after = "
from scipy.optimize import LinearConstraint
from scipy.sparse import coo_array
def constraints():
    row_ids.extend([len(lower)] * len(columns))
    col_ids.extend(columns)
    data.extend(values)
    ...
    LinearConstraint(coo_array((data, (row_ids, col_ids)), shape=(len(lower), n_var)).tocsc(), lower, upper)
";
    assert!(scipy_rule("dense-constraint-rows", after).is_empty());
}

#[test]
fn dense_constraint_rows_requires_matching_siblings_and_imports() {
    let source = "
import numpy
import scipy.optimize as opt
def build():
    for k in keys:
        row = numpy.zeros(n)
        row[k] = value
        rows.append(row)
    return opt.LinearConstraint(rows)
";
    let diagnostics = scipy_rule("dense-constraint-rows", source);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(&source[diagnostics[0].range], "rows.append(row)");
    for (before, after) in [
        ("row[k]", "other[k]"),
        ("row[k] = value", "row[k] += value"),
        ("numpy.zeros", "numpy.ones"),
        ("rows.append(row)", "rows.append(other)"),
        ("rows.append(row)", "if k: rows.append(row)"),
        ("rows.append(row)", "saved = rows.append(row)"),
        (
            "opt.LinearConstraint(rows)",
            "custom.LinearConstraint(rows)",
        ),
        ("build()", "build(numpy)"),
        ("build()", "build(opt)"),
        (
            "        row[k] = value\n        rows.append(row)",
            "        rows.append(row)\n        row[k] = value",
        ),
    ] {
        let changed = source.replace(before, after);
        assert!(
            scipy_rule("dense-constraint-rows", &changed).is_empty(),
            "{changed}"
        );
    }
}

#[test]
fn audit7b_scipy_regressions() {
    // P0 #1: Variable dict keys are not matched as literal minimize option names.
    let var_key = "from scipy.optimize import minimize\ntol = 'maxiter'\nminimize(f, x0, method='BFGS', options={tol: 200})\nminimize(f, x0, method='trust-constr', options={scale: val})\n";
    assert!(scipy_rule("minimize-unknown-option", var_key).is_empty());

    // P0 #2: Empty CSR write inside a class nested inside a function is still detected.
    let nested_class = "from scipy import sparse\ndef make():\n    class Builder:\n        m = sparse.csr_matrix((10, 10))\n        m[0, 1] = 2.0\n    return Builder\n";
    assert_eq!(scipy_rule("empty-csr-write", nested_class).len(), 1);

    // P1 #1: member_import does not reuse TYPE_CHECKING or late-bound imports in class scope.
    let type_checking = "from typing import TYPE_CHECKING\nimport numpy as np\nimport scipy\nif TYPE_CHECKING:\n    from scipy.linalg import issymmetric\ndef f(A):\n    return np.array_equal(A, A.T)\n";
    let hits = scipy_rule("exact-symmetry-check", type_checking);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());

    let late_in_class = "import numpy as np\nimport scipy\nclass C:\n    ok = np.array_equal(A, A.T)\nfrom scipy.linalg import issymmetric\n";
    let hits = scipy_rule("exact-symmetry-check", late_in_class);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());

    // P1 #2: Multiline parenthesized receiver preserves parentheses on rewrite.
    let ml_interp = "import scipy.interpolate\nf = (scipy\n .interpolate).interp1d(x, y)\n";
    let hits = scipy_rule("legacy-interpolate", ml_interp);
    assert_eq!(hits.len(), 1);
    let fixed_ml = apply_fixes(ml_interp, &hits, true).0;
    assert!(
        fixed_ml.contains("(scipy\n .interpolate).make_interp_spline(x, y, k=1, axis=-1)"),
        "{fixed_ml}"
    );
    assert!(
        xpx::check_source(
            &fixed_ml,
            Path::new("t.py"),
            &RuleSet::from_selectors(&["scipy/legacy-interpolate".into()], &[]).unwrap()
        )
        .syntax_error
        .is_none()
    );

    // P1 #3: Yield expression in comprehension iterable or PDF argument stays parenthesized.
    let yield_pdf = "import numpy as np\nimport scipy\ndef g():\n    return np.exp(-0.5 * (yield z) ** 2) / np.sqrt(2 * np.pi)\n";
    let hits = scipy_rule("hand-written-normal-pdf", yield_pdf);
    assert_eq!(hits.len(), 1);
    let fixed_pdf = apply_fixes(yield_pdf, &hits, true).0;
    assert!(fixed_pdf.contains("norm.pdf((yield z))"), "{fixed_pdf}");

    let yield_comp = "import numpy as np\nfrom scipy import stats\ndef g():\n    return np.array([stats.norm.cdf(v) for v in (yield x)])\n";
    let hits = scipy_rule("per-value-scipy-call", yield_comp);
    assert_eq!(hits.len(), 1);
    let fixed_comp = apply_fixes(yield_comp, &hits, true).0;
    assert!(
        fixed_comp.contains("stats.norm.cdf(np.asarray((yield x)))"),
        "{fixed_comp}"
    );

    // P1 #4: Parenthesized expression directly after keyword preserves token boundary.
    let glued =
        "from scipy import optimize\ndef g(f, x0):\n    return(optimize.leastsq(f, x0))[0]\n";
    let hits = scipy_rule("legacy-optimize", glued);
    assert_eq!(hits.len(), 1);
    let fixed_glued = apply_fixes(glued, &hits, true).0;
    assert!(
        fixed_glued.contains("return optimize.least_squares(f, x0).x"),
        "{fixed_glued}"
    );

    // Audit #9a P1: ckdtree withholds fix inside explicit compat code.
    let compat_ckdtree = "import scipy\nfrom scipy.spatial import cKDTree\nif scipy.__version__ < '1.6':\n    tree = cKDTree(pts)\n";
    let hits = scipy_rule("ckdtree", compat_ckdtree);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());
}

#[test]
fn bracket_doubling_loops_need_a_sign_test_of_the_doubled_value() {
    let imports = "import numpy as np\nfrom scipy.optimize import brentq";
    let example = format!(
        "{imports}\nhi = 1.0\nwhile f(hi) < 0.0:\n    hi *= 2.0\nroot = brentq(f, lo, hi)\n"
    );
    let hits = scipy_rule("bracket-doubling-loop", &example);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());
    assert_eq!(&example[hits[0].range], "while f(hi) < 0.0:\n    hi *= 2.0");
    assert!(hits[0].message.starts_with("This loop doubles hi until"));

    for (body, expected) in [
        (
            "while g(f(x=self.hi)) < 0:\n    if ok:\n        self.hi *= 2",
            1,
        ),
        ("while f(hi) < 0:\n    step *= 2\n    hi *= 2", 1),
        (
            "while np.any(s := f(hi) < 0):\n    hi = np.where(s, 2.0 * hi - lo, hi)",
            1,
        ),
        (
            "while f(a) < 0:\n    a *= 2\n    b = np.where(s, 2.0 * b - lo, b)",
            2,
        ),
        ("while hi < 10:\n    hi *= 2", 0),
        ("while f(hi):\n    hi *= 2", 0),
        ("while f(lo) < 0:\n    hi *= 2", 0),
        ("while f(hi) < 0:\n    hi *= 3", 0),
        ("while f(hi) < 0:\n    hi += 2", 0),
        (
            "while f(hi) < 0:\n    def g(hi):\n        hi *= 2\n    hi = g(hi)",
            0,
        ),
        ("while True:\n    hi = np.where(s, 2.0 * hi - lo, lo)", 0),
        ("while True:\n    hi = np.where(s, 3.0 * hi - lo, hi)", 0),
        ("while True:\n    hi = xp.where(s, 2.0 * hi - lo, hi)", 0),
    ] {
        let source = format!("{imports}\n{body}\n");
        let hits = scipy_rule("bracket-doubling-loop", &source);
        assert_eq!(hits.len(), expected, "{body}");
    }
}

#[test]
fn callable_metrics_become_names_and_keep_their_parameters() {
    let imports = "import scipy as sp\nfrom scipy.spatial import distance\nfrom scipy.spatial.distance import cdist, cityblock, euclidean as euc, pdist";
    for (before, after) in [
        (
            "D = cdist(X, Y, distance.euclidean)",
            "D = cdist(X, Y, \"euclidean\")",
        ),
        (
            "distance.pdist(X, metric=cityblock)",
            "distance.pdist(X, metric=\"cityblock\")",
        ),
        ("pdist(X, cityblock)", "pdist(X, \"cityblock\")"),
        ("cdist(X, Y, euc)", "cdist(X, Y, \"euclidean\")"),
        (
            "sp.spatial.distance.cdist(X, Y, sp.spatial.distance.mahalanobis, VI=VI)",
            "sp.spatial.distance.cdist(X, Y, \"mahalanobis\", VI=VI)",
        ),
        (
            "cdist(X, Y, distance.cosine, out=d['a'])",
            "cdist(X, Y, 'cosine', out=d['a'])",
        ),
    ] {
        scipy_rewrite("callable-metric", imports, before, after);
    }
    for clean in [
        "cdist(X, Y, 'euclidean')",
        "cdist(X, distance.euclidean)",
        "cdist(X, *rest, distance.euclidean)",
        "pdist(X, None, distance.euclidean)",
        "cdist(X, Y, distance.directed_hausdorff)",
        "cdist(X, Y, lambda u, v: distance.euclidean(u, v))",
        "other.cdist(X, Y, distance.euclidean)",
        "def f(cityblock):\n    return cdist(X, Y, cityblock)",
    ] {
        let source = format!("{imports}\n{clean}\n");
        assert!(scipy_rule("callable-metric", &source).is_empty(), "{clean}");
    }
    let source = format!("{imports}\ns = f\"{{cdist(X, Y, cityblock)}}\"\n");
    let hits = scipy_rule("callable-metric", &source);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].fix.is_none());
}

#[test]
fn cdf_complements_use_separate_measured_lists() {
    let imports = "from scipy import stats\nfrom scipy.stats import norm";
    for (before, after) in [
        (
            "pvalue = 2 * (1 - stats.norm.cdf(np.abs(z)))",
            "pvalue = 2 * stats.norm.sf(np.abs(z))",
        ),
        ("p = 1.0 - norm.cdf(z, loc=1)", "p = norm.sf(z, loc=1)"),
        ("p = 1. - stats.t(5).cdf(z)", "p = stats.t(5).sf(z)"),
        (
            "p = 1 - stats.beta.cdf(z, 2, 3)",
            "p = stats.beta.sf(z, 2, 3)",
        ),
        (
            "p = 1 - stats.poisson.sf(k, 3)",
            "p = stats.poisson.cdf(k, 3)",
        ),
        (
            "p = (1 - stats.lognorm(s).sf(z)) ** 2",
            "p = stats.lognorm(s).cdf(z) ** 2",
        ),
        (
            "p = a if b else(1 - norm.sf(z))",
            "p = a if b else(norm.cdf(z))",
        ),
        ("p = a and(1 - norm.sf(z)) * 2", "p = a and norm.cdf(z) * 2"),
        ("p = 1 - norm.cdf(\n    z\n)", "p = (norm.sf(\n    z\n))"),
    ] {
        scipy_rewrite("cdf-complement", imports, before, after);
    }
    for clean in [
        "2 - norm.cdf(z)",
        "norm.cdf(z) - 1",
        "1 - stats.lognorm.cdf(z, 1)",
        "1 - stats.f.cdf(z, 3, 4)",
        "1 - stats.poisson.cdf(k, 3)",
        "1 - stats.beta.sf(z, 2, 3)",
        "1 - stats.pareto.sf(z, 2)",
        "1 - stats.binom.cdf(3, 10, 0.2)",
        "1 - model.cdf(z)",
        "1 - norm.cdf(\n    z  # score\n)",
        "def f(norm):\n    return 1 - norm.cdf(z)",
    ] {
        let source = format!("{imports}\n{clean}\n");
        assert!(scipy_rule("cdf-complement", &source).is_empty(), "{clean}");
    }
}

#[test]
fn ckdtree_calls_are_renamed_where_kdtree_is_in_scope() {
    let imports =
        "import scipy as sp\nfrom scipy import spatial\nfrom scipy.spatial import KDTree, cKDTree";
    for (before, after) in [
        ("tree = cKDTree(points)", "tree = KDTree(points)"),
        (
            "d = spatial.cKDTree(X, leafsize=8).query(p)",
            "d = spatial.KDTree(X, leafsize=8).query(p)",
        ),
        ("sp.spatial.cKDTree(X)", "sp.spatial.KDTree(X)"),
        (
            "(spatial  # note\n .cKDTree)(X)",
            "(spatial  # note\n .KDTree)(X)",
        ),
    ] {
        scipy_rewrite("ckdtree", imports, before, after);
    }
    for unfixed in [
        "from scipy.spatial import cKDTree\ncKDTree(X)\n",
        "from scipy.spatial import KDTree as T, cKDTree\ncKDTree(X)\n",
        "from scipy.spatial import cKDTree\nfrom sklearn.neighbors import KDTree\ncKDTree(X)\n",
    ] {
        let hits = scipy_rule("ckdtree", unfixed);
        assert_eq!(hits.len(), 1, "{unfixed}");
        assert!(hits[0].fix.is_none(), "{unfixed}");
        assert_eq!(&unfixed[hits[0].range], "cKDTree(X)");
    }
    for clean in [
        "from scipy.spatial import cKDTree as KDTree\nKDTree(X)\n",
        "from scipy.spatial import cKDTree\nisinstance(tree, cKDTree)\n",
        "import scipy\nfrom fast import cKDTree\ncKDTree(X)\n",
    ] {
        assert!(scipy_rule("ckdtree", clean).is_empty(), "{clean}");
    }
}

#[test]
fn factorial_ratios_become_comb_in_all_four_orders() {
    let imports = "from scipy import special\nfrom scipy.special import comb, factorial";
    for (before, after) in [
        (
            "ways = special.factorial(n) / (special.factorial(k) * special.factorial(n - k))",
            "ways = special.comb(n, k)",
        ),
        (
            "special.factorial(n) / (special.factorial(n - k) * special.factorial(k))",
            "special.comb(n, k)",
        ),
        (
            "factorial(n) / factorial(k) / factorial(n - k)",
            "comb(n, k)",
        ),
        (
            "factorial(n) / factorial(n - k) / factorial(k)",
            "comb(n, k)",
        ),
        (
            "p**k * (factorial(n - 1) / (factorial(k + 1) * factorial(n - 1 - (k + 1))))",
            "p**k * comb(n - 1, k + 1)",
        ),
    ] {
        scipy_rewrite("comb-by-factorials", imports, before, after);
    }
    for clean in [
        "factorial(n) / factorial(k)",
        "factorial(n) / factorial(k) * factorial(n - k)",
        "factorial(n) / (factorial(k) * factorial(k - n))",
        "factorial(n) / (factorial(k) * factorial(n - j))",
        "factorial(n) / (factorial(k) + factorial(n - k))",
        "factorial(n) / (special.factorial(k) * factorial(n - k))",
        "factorial(n, exact=True) / (factorial(k) * factorial(n - k))",
        "gamma(n) / (gamma(k) * gamma(n - k))",
        "special.factorial(n) / (  # ways\n    special.factorial(k) * special.factorial(n - k))",
    ] {
        let source = format!("{imports}\n{clean}\n");
        assert!(
            scipy_rule("comb-by-factorials", &source).is_empty(),
            "{clean}"
        );
    }
    for unfixed in [
        "from scipy.special import factorial\nfactorial(n) / factorial(k) / factorial(n - k)\n",
        "from scipy.special import comb, factorial\nfactorial(n) / (  # ways\n    factorial(k) * factorial(n - k))\n",
    ] {
        let hits = scipy_rule("comb-by-factorials", unfixed);
        assert_eq!(hits.len(), 1, "{unfixed}");
        assert!(hits[0].fix.is_none(), "{unfixed}");
        assert!(hits[0].message.ends_with("comb(n, k)."));
    }
}

#[test]
fn audit8c_scipy_solve_in_loop_walrus_comprehension() {
    let source = "\
from scipy import linalg
results = [linalg.solve(A := make_matrix(), b) for b in rhs_list]
";
    assert!(scipy_rule("solve-in-loop", source).is_empty());
}

#[test]
fn simpson_requires_keyword_only_x_on_scipy_1_14() {
    let hits = removed_names(
        "import scipy.integrate as si
si.simps(y, x)
si.simps(y, x, 0.5)
si.simps(*values)
si.simps(y, **options)
si.simps(y, x=x)
",
    );
    assert_eq!(hits.len(), 5);
    assert!(hits[..4].iter().all(|d| d.fix.is_none()));
    assert_eq!(
        hits[4].fix.as_ref().expect("keyword x").applicability(),
        Safe
    );
}

#[test]
fn single_use_frozen_matches_allowlisted_forms_and_aliases() {
    let source = "\
import scipy as sp
from scipy import stats, stats as st
from scipy.stats import f, f as f_dist, chi2 as chi2_dist, gennorm as gn
a_val = float(2 * f(a, b).sf(x))
b_val = stats.chi2(df).sf(x)
c_val = stats.t(5).ppf(p)
d_val = stats.gennorm(nu).var()
e_val = stats.gennorm(beta=nu).var()
f_val = st.t(5).ppf(0.975)
g_val = f_dist(3, 10).sf(2.0)
h_val = sp.stats.chi2(3).sf(2.0)
i_val = chi2_dist(df).sf(x)
j_val = gn(beta=1.4).var()
";
    let hits = scipy_rule("single-use-frozen", source);
    let expected = [
        (
            "f(a, b).sf(x)",
            "Call f.sf(x, a, b) directly instead of freezing f for one evaluation.",
        ),
        (
            "stats.chi2(df).sf(x)",
            "Call stats.chi2.sf(x, df) directly instead of freezing stats.chi2 for one evaluation.",
        ),
        (
            "stats.t(5).ppf(p)",
            "Call stats.t.ppf(p, 5) directly instead of freezing stats.t for one evaluation.",
        ),
        (
            "stats.gennorm(nu).var()",
            "Call stats.gennorm.var(nu) directly instead of freezing stats.gennorm for one evaluation.",
        ),
        (
            "stats.gennorm(beta=nu).var()",
            "Call stats.gennorm.var(beta=nu) directly instead of freezing stats.gennorm for one evaluation.",
        ),
        (
            "st.t(5).ppf(0.975)",
            "Call st.t.ppf(0.975, 5) directly instead of freezing st.t for one evaluation.",
        ),
        (
            "f_dist(3, 10).sf(2.0)",
            "Call f_dist.sf(2.0, 3, 10) directly instead of freezing f_dist for one evaluation.",
        ),
        (
            "sp.stats.chi2(3).sf(2.0)",
            "Call sp.stats.chi2.sf(2.0, 3) directly instead of freezing sp.stats.chi2 for one evaluation.",
        ),
        (
            "chi2_dist(df).sf(x)",
            "Call chi2_dist.sf(x, df) directly instead of freezing chi2_dist for one evaluation.",
        ),
        (
            "gn(beta=1.4).var()",
            "Call gn.var(beta=1.4) directly instead of freezing gn for one evaluation.",
        ),
    ];
    assert_eq!(hits.len(), expected.len());
    for (hit, (slice, msg)) in hits.iter().zip(expected) {
        assert_eq!(hit.severity, Severity::Info);
        assert!(hit.fix.is_none(), "{slice}");
        assert_eq!(&source[hit.range], slice);
        assert_eq!(hit.message, msg);
    }
    assert_eq!(apply_fixes(source, &hits, false), (source.to_string(), 0));
    assert_eq!(apply_fixes(source, &hits, true), (source.to_string(), 0));

    let pack_rules = RuleSet::from_selectors(&["scipy".into()], &[]).expect("scipy pack");
    let pack_result = xpx::check_source(source, Path::new("sample.py"), &pack_rules);
    assert!(pack_result.syntax_error.is_none());
    let pack_hits: Vec<_> = pack_result
        .diagnostics
        .iter()
        .filter(|d| d.rule.id == "scipy/single-use-frozen")
        .collect();
    assert_eq!(pack_hits.len(), expected.len());
}

#[test]
fn single_use_frozen_skips_disallowed_forms_parents_and_contexts() {
    let source = "\
import numpy as np
from numpy import log
import scipy
from scipy import stats
from scipy.stats import f

# Wrong arities, keywords, loc/scale, duplicates
f(a).sf(x)
f(a, b, 0).sf(x)
f(a, b, loc=0).sf(x)
f(a, b).sf(x, loc=0)
f(a, b).sf()
f(a, b).sf(x, y)
stats.chi2(a, b).sf(x)
stats.chi2(df=3).sf(x)
stats.chi2(df, scale=2).sf(x)
stats.t(df=5).ppf(p)
stats.t(5, loc=0).ppf(p)
stats.t(5).ppf(p, scale=1)
stats.gennorm(nu, scale=2).var()
stats.gennorm(nu, beta=nu).var()
stats.gennorm(loc=0).var()
stats.gennorm(beta=nu, loc=0).var()
stats.gennorm(nu).var(1)
stats.gennorm(nu).var(ddof=1)

# Non-simple arguments
stats.t(obj.df).ppf(p)
stats.t(5).ppf(obj.p)
stats.t(fetch()).ppf(take())
stats.t(5).ppf(1 - p)
stats.t(-5).ppf(p)
f(a + 1, b).sf(x)
stats.t(5).ppf(probs[0])
f(*args).sf(x)
stats.gennorm(**kw).var()
stats.t(5j).ppf(p)
stats.t(True).ppf(p)
stats.t(None).ppf(p)
stats.t('5').ppf(p)

# Non-allowlisted distributions, methods, saved receivers, method references
rv = stats.t(5)
rv.ppf(p)
fn = stats.t(5).ppf
stats.t(5).rvs(10)
stats.t(5).expect()
stats.norm().sf(x)
stats.t(5).sf(x)
f(a, b).ppf(p)
stats.t(5).var()

# Comments
stats.t(5  # df
).ppf(p)
stats.t(5).ppf(p  # prob
)

# Competing parents
1 - stats.chi2(df).sf(x)
1.0 - f(a, b).sf(x)
a - f(a, b).sf(x)
np.log(stats.chi2(df).sf(x))
np.log(f(a, b).sf(x))
log(stats.chi2(df).sf(x))

# Compat guards
if scipy.__version__ >= '1.10':
    stats.t(5).ppf(p)
if hasattr(stats, 't'):
    stats.t(5).ppf(p)
try:
    stats.t(5).ppf(p)
except AttributeError:
    pass

# Loops and comprehensions
for p in ps:
    stats.t(5).ppf(p)
while cond:
    stats.t(5).ppf(p)
_ = [stats.t(5).ppf(p) for p in ps]
_ = (stats.chi2(df).sf(x) for x in xs)
_ = {stats.gennorm(nu).var() for nu in nus}
_ = {k: stats.gennorm(nu).var() for k, nu in items}
_ = [y for y in stats.t(5).ppf(probs)]
";
    let hits = scipy_rule("single-use-frozen", source);
    assert!(
        hits.is_empty(),
        "unexpected hits: {:?}",
        hits.iter().map(|d| &source[d.range]).collect::<Vec<_>>()
    );
}

#[test]
fn single_use_frozen_binding_invalidation_per_module() {
    let cases = [
        // Star import after import
        "from scipy import stats\nfrom m import *\nstats.t(5).ppf(p)\n",
        "from scipy.stats import t as td\nfrom m import *\ntd(5).ppf(p)\n",
        // Parameter shadowing
        "from scipy import stats\ndef fn(stats):\n    return stats.t(5).ppf(p)\n",
        "from scipy.stats import f as fd\ndef fn(fd):\n    return fd(a, b).sf(x)\n",
        // Competing imports in branches (even when last binding looks valid)
        "if cond:\n    from other import stats\nelse:\n    from scipy import stats\nstats.t(5).ppf(p)\n",
        "if cond:\n    from scipy import stats\nelse:\n    from other import stats\nstats.t(5).ppf(p)\n",
        "if cond:\n    from other import t as td\nelse:\n    from scipy.stats import t as td\ntd(5).ppf(p)\n",
        "if cond:\n    from scipy.stats import t as td\nelse:\n    from scipy.stats import chi2 as td\ntd(5).ppf(p)\n",
        // Sibling global reassignment
        "from scipy import stats\ndef rebind():\n    global stats\n    stats = other\nstats.t(5).ppf(p)\n",
        "from scipy.stats import gennorm as gn\ndef rebind():\n    global gn\n    gn = other\ngn(nu).var()\n",
        // Closure nonlocal rebinding
        "from scipy import stats\ndef outer():\n    from scipy import stats as st\n    def inner():\n        nonlocal st\n        st = other\n    return st.t(5).ppf(p)\n",
        "from scipy import stats\ndef outer():\n    from scipy.stats import chi2 as c2\n    def inner():\n        nonlocal c2\n        c2 = other\n    return c2(df).sf(x)\n",
    ];
    for source in cases {
        let hits = scipy_rule("single-use-frozen", source);
        assert!(hits.is_empty(), "expected no hits for:\n{source}");
    }
}

#[test]
fn single_use_frozen_unrelated_types_and_lookalikes() {
    let negatives = [
        // Unrelated stdlib operations and shadowed builtin factories
        "\
from scipy import stats
a = {1} | {2}
b = frozenset({1}) & frozenset({2})
c = flags & 4
d = lookup['t'](5).ppf(p)
def fn(set, frozenset, list, format):
    return set(5).ppf(p), frozenset(a, b).sf(x), list(nu).var(), format(df).sf(x)
",
        // User object replacing stats
        "\
import scipy
class FakeStats:
    def t(self, df):
        return self
    def ppf(self, p):
        return p
stats = FakeStats()
stats.t(5).ppf(p)
",
        // Same-module subclass overriding t and sf
        "\
from scipy import stats
class Base:
    def t(self, df):
        return stats.t(df)
class Sub(Base):
    def t(self, df):
        return Custom()
Sub().t(5).ppf(p)
",
        "\
from scipy import stats
class CustomF(stats.rv_continuous):
    def sf(self, x, *args):
        return x
cf = CustomF()
cf(a, b).sf(x)
CustomF()(a, b).sf(x)
",
        // __getattr__ proxy
        "\
from scipy import stats
class Proxy:
    def __getattr__(self, attr):
        return lambda df: Custom()
Proxy().t(5).ppf(p)
",
        // Descriptor raising AttributeError when disabled
        "\
from scipy import stats
class Disabled:
    def __get__(self, instance, owner):
        raise AttributeError('unavailable')
class Conditional:
    t = Disabled()
Conditional().t(5).ppf(p)
",
        // Annotation does not prove SciPy binding
        "\
from scipy import stats
def fn(s: stats.rv_continuous):
    return s(5).ppf(p)
",
    ];
    for source in negatives {
        let hits = scipy_rule("single-use-frozen", source);
        assert!(hits.is_empty(), "expected no hits for:\n{source}");
    }

    // Shadowing unrelated builtins must not silence an otherwise valid match.
    let shadowed_builtins = "\
from scipy import stats
def fn(set, frozenset, list, format):
    return stats.t(5).ppf(p)
";
    let hits = scipy_rule("single-use-frozen", shadowed_builtins);
    assert_eq!(hits.len(), 1);
    assert_eq!(&shadowed_builtins[hits[0].range], "stats.t(5).ppf(p)");
}

#[test]
fn single_use_frozen_multiline_paths_and_argument_lists() {
    for multiline_path in [
        "from scipy import stats\nx = (stats\n     .t)(5).ppf(0.9)\n",
        "from scipy import stats\nx = (stats\n    .gennorm(1.4)).var()\n",
    ] {
        let hits = scipy_rule("single-use-frozen", multiline_path);
        assert!(
            hits.is_empty(),
            "multiline distribution path should be skipped:\n{multiline_path}"
        );
    }

    let multiline_args = "\
from scipy import stats
a = stats.f(
    3,
    10,
).sf(
    2.0,
)
b = stats.gennorm(
    beta=1.4,
).var()
c = (
    stats.t(5)
    .ppf(0.9)
)
";
    let hits = scipy_rule("single-use-frozen", multiline_args);
    let expected = [
        (
            "stats.f(\n    3,\n    10,\n).sf(\n    2.0,\n)",
            "Call stats.f.sf(2.0, 3, 10) directly instead of freezing stats.f for one evaluation.",
        ),
        (
            "stats.gennorm(\n    beta=1.4,\n).var()",
            "Call stats.gennorm.var(beta=1.4) directly instead of freezing stats.gennorm for one evaluation.",
        ),
        (
            "stats.t(5)\n    .ppf(0.9)",
            "Call stats.t.ppf(0.9, 5) directly instead of freezing stats.t for one evaluation.",
        ),
    ];
    assert_eq!(hits.len(), expected.len());
    for (hit, (slice, msg)) in hits.iter().zip(expected) {
        assert_eq!(hit.severity, Severity::Info);
        assert!(hit.fix.is_none());
        assert_eq!(&multiline_args[hit.range], slice);
        assert_eq!(hit.message, msg);
    }
}

#[test]
fn sparse_matrix_star_matmul_positive_origins_and_imports() {
    let expected_msg = "Here * multiplies sparse matrices, but on sparse arrays it multiplies entries. Use @ to keep matrix multiplication explicit.";

    let spec_case = "\
from scipy import sparse
matrix = sparse.random(8, 8, 0.3).tocsr()
product = matrix * matrix
";
    let hits = scipy_rule("sparse-matrix-star-matmul", spec_case);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].severity, Severity::Info);
    assert!(hits[0].fix.is_none());
    assert_eq!(&spec_case[hits[0].range], "matrix * matrix");
    assert_eq!(hits[0].message, expected_msg);

    let all_origins = "\
import scipy
import scipy.sparse as sp
from scipy import sparse
from scipy.sparse import bsr_matrix, coo_matrix, csc_matrix, csr_matrix as csr, dia_matrix, diags, dok_matrix, eye, lil_matrix, rand, random, spdiags

a = csr(data)
b = csc_matrix(data)
c = coo_matrix(data).tocsr(copy=True)
d = bsr_matrix(data)
e = dia_matrix(data).tocsc()
f = dok_matrix(data)
g = lil_matrix(data)
h = random(8, 8, 0.3)
i = rand(8, 8, 0.3)
j = eye(8)
k = diags([1.0, 2.0])
l = spdiags([1.0, 2.0], 0, 2, 2)
m = h.tocsr()
n: object = sp.eye(8).tocsc()

p1 = a * b
p2 = c * d
p3 = e * f
p4 = g * m
p5 = i * j
p6 = k * l
p7 = n * scipy.sparse.csr_matrix(data)
p8 = sp.random(4, 4).tocsr() * sparse.rand(4, 4).tocsc()
p9 = h.tocsr() * h.tocsc()

class MatrixHolder:
    cm = sparse.csr_matrix(data)
    cp = cm * cm
";
    let hits = scipy_rule("sparse-matrix-star-matmul", all_origins);
    let slices: Vec<&str> = hits.iter().map(|d| &all_origins[d.range]).collect();
    assert_eq!(
        slices,
        [
            "a * b",
            "c * d",
            "e * f",
            "g * m",
            "i * j",
            "k * l",
            "n * scipy.sparse.csr_matrix(data)",
            "sp.random(4, 4).tocsr() * sparse.rand(4, 4).tocsc()",
            "h.tocsr() * h.tocsc()",
            "cm * cm",
        ]
    );
    assert!(
        hits.iter()
            .all(|d| d.severity == Severity::Info && d.fix.is_none() && d.message == expected_msg)
    );
}

#[test]
fn sparse_matrix_star_matmul_negative_controls() {
    let source = "\
from scipy import sparse
from scipy.sparse import csr_array, csc_array, csr_matrix, eye_array, diags_array

arr_rand = sparse.random_array((8, 8), density=0.3).tocsr()
arr_csr = csr_array(data)
arr_csc = csc_array(data)
mat = csr_matrix(data)
double_conv = sparse.random(8, 8, 0.3).tocsr().tocsc()
unk = make_something().tocsr()

# Sparse arrays and array conversions
r1 = arr_rand * arr_rand
r2 = arr_csr * arr_csc
r3 = eye_array(4) * diags_array([1.0, 2.0])
r4 = sparse.random_array((4, 4)).tocsc() * sparse.random_array((4, 4)).tocsr()

# Scalars, mixed operands, unknown .tocsr(), augmented assignment, and @
r5 = 2.0 * mat
r6 = mat * 2
r7 = mat * arr_csr
r8 = arr_csr * mat
r9 = mat * unknown
r10 = unk * unk
r11 = unk * mat
r12 = double_conv * double_conv
r13 = mat @ mat
mat *= mat

def typed_params(a: sparse.csr_matrix, b: sparse.csc_matrix):
    return a * b, a.tocsr() * b.tocsc()

def mixed_branches(flag):
    if flag:
        m = sparse.csr_matrix(data)
    else:
        m = sparse.csr_array(data)
    return m * m
";
    let hits = scipy_rule("sparse-matrix-star-matmul", source);
    assert!(hits.is_empty(), "expected no hits, got: {hits:?}");
}

#[test]
fn sparse_matrix_star_matmul_shadowing_scoping_and_cycles() {
    let negatives = [
        // Wildcard import invalidates module-level sparse and matrix bindings
        "\
from scipy import sparse
from compat import *
m = sparse.csr_matrix(data)
p = m * m
",
        // Parameter shadowing scipy.sparse
        "\
from scipy import sparse
def fn(sparse):
    m = sparse.csr_matrix(data)
    return m * m
",
        // Outer parameter shadowed by inner import must not treat outer matrix as SciPy
        "\
from scipy import sparse
def outer(sparse):
    m = sparse.csr_matrix(data)
    def inner():
        from scipy import sparse
        return m * m
    return inner()
",
        // Competing imports (external or matrix vs array alias)
        "\
if cond:
    from other import sparse
else:
    from scipy import sparse
m = sparse.csr_matrix(data)
p = m * m
",
        "\
if cond:
    from scipy.sparse import csr_matrix as make_sp
else:
    from scipy.sparse import csr_array as make_sp
m = make_sp(data)
p = m * m
",
        // Global / nonlocal rebinding of import or matrix variable
        "\
from scipy import sparse
def rebind():
    global sparse
    sparse = other
m = sparse.csr_matrix(data)
p = m * m
",
        "\
from scipy import sparse
m = sparse.csr_matrix(data)
def rebind():
    global m
    m = sparse.csr_array(data)
p = m * m
",
        "\
from scipy import sparse
def outer():
    m = sparse.csr_matrix(data)
    def inner():
        nonlocal m
        m = 2
    return m * m
",
        // PEP 695 type parameters shadowing sparse or the matrix variable
        "\
from scipy import sparse
def fn[sparse](x):
    m = sparse.csr_matrix(x)
    return m * m
",
        "\
from scipy import sparse
m = sparse.csr_matrix(data)
def fn[m]():
    return m * m
",
        // Class body use before binding and class-scope name mangling
        "\
from scipy import sparse
class C:
    p = m * m
    m = sparse.csr_matrix(data)
",
        "\
from scipy import sparse as __sp
class C:
    def f(self):
        m = __sp.csr_matrix(data)
        return m * m
",
        "\
from scipy import sparse
__m = sparse.csr_matrix(data)
class C:
    def f(self):
        return __m * __m
",
        // Self-referential assignments and recursive calls must never stack overflow
        "\
from scipy import sparse
def f():
    return f()
x = f()
y = x.copy()
m = m.tocsr()
p1 = x * x
p2 = y * y
p3 = m * m
",
    ];
    for source in negatives {
        let hits = scipy_rule("sparse-matrix-star-matmul", source);
        assert!(
            hits.is_empty(),
            "expected no hits for:\n{source}\ngot: {hits:?}"
        );
    }
}

#[test]
fn sparse_matrix_star_matmul_factory_formats_and_bounded_receiver() {
    let positives = "\
from scipy import sparse
a = sparse.eye(2, k=1, format='csr')
b = sparse.random(4, 4, 0.3, 'csr')
c = sparse.diags([1.0, 2.0], format=None)
d = sparse.spdiags([1.0, 2.0], 0, 2, 2, 'csc')
p1 = a * a
p2 = b * b
p3 = c * d
";
    let hits = scipy_rule("sparse-matrix-star-matmul", positives);
    let slices: Vec<&str> = hits.iter().map(|d| &positives[d.range]).collect();
    assert_eq!(slices, ["a * a", "b * b", "c * d"]);

    let negatives = "\
from scipy import sparse
f1 = sparse.eye(2, k=1, format='array')
f2 = sparse.eye(2, 2, 1, float, 'array')
f3 = sparse.random(2, 2, 0.5, 'array')
f4 = sparse.random(2, 2, 0.5, format='array')
f5 = sparse.rand(2, 2, 0.5, 'array')
f6 = sparse.rand(2, 2, 0.5, format='dense')
f7 = sparse.diags([1.0, 2.0], 0, None, 'array')
f8 = sparse.diags([1.0, 2.0], format=fmt)
f9 = sparse.spdiags([1.0, 2.0], 0, 2, 2, 'array')
f10 = sparse.spdiags([1.0, 2.0], 0, format='array')
f11 = sparse.eye(*dims)
f12 = sparse.random(2, 2, **opts)
r = (f1 * f1, f2 * f2, f3 * f3, f4 * f4, f5 * f5, f6 * f6, f7 * f7, f8 * f8, f9 * f9, f10 * f10, f11 * f11, f12 * f12)

# Multi-binding conversion receiver is bounded and does not rescan quadratically
a = sparse.eye(2)
a = sparse.eye(2)
b = a.tocsr()
q = b * b
";
    let hits = scipy_rule("sparse-matrix-star-matmul", negatives);
    assert!(hits.is_empty(), "expected no hits, got: {hits:?}");
}
