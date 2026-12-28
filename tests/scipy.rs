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
