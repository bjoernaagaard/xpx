use ruff_diagnostics::Applicability::{self, Safe, Unsafe};
use xpx::registry::Severity;

use super::{apply_fixes, findings};

const SORT: &str = "numpy/sort-then-select";
const SUM: &str = "numpy/sum-of-products";
const NORM: &str = "numpy/norm-by-hand";
const WHERE: &str = "numpy/where-shortcut";
const LOOP: &str = "numpy/indexed-sum-loop";
const EINSUM: &str = "numpy/einsum-optimize";
const CONVERSION: &str = "python/same-type-conversion";
const FLOAT: &str = "python/float-around-number";

fn assert_reports(rule: &str, source: &str, expected: &[(&str, Option<Applicability>)]) {
    let diagnostics = findings(rule, source);
    let actual = diagnostics
        .iter()
        .map(|d| {
            assert_eq!(d.severity, Severity::Warning);
            (
                &source[d.range],
                d.fix.as_ref().map(ruff_diagnostics::Fix::applicability),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, expected, "{source}");
    let (fixed, _) = apply_fixes(source, &diagnostics, true);
    ruff_python_parser::parse_module(&fixed).expect("fixed file parses");
}

#[test]
fn selection_distinguishes_positions_from_values_and_requires_a_bound() {
    let source = r"
import numpy as n
def f(data):
    a = n.asarray(data, dtype=float)
    n.sort(a)[1]
    if a.ndim != 1 or a.size < 3: return
    n.sort(a)[0]
    n.sort(a)[-1]
    n.sort(a)[:5]
    n.sort(a)[-5:]
    n.sort(a)[::-1][:5]
    a[n.argsort(a)]
    n.argsort(a)[0]
    n.argsort(a)[-1]
    n.argsort(a)[:5]
    n.argsort(a)[-5:]
    n.argsort(a)[::-1][:5]
    n.argsort(a)[-5:][::-1]
    n.argsort(n.argsort(a))
    n.sort(a)[-2]
    n.sort(a)[2]
    n.sort(a)[3]
    n.sort(a)[-4]
    n.sort(a)[:100]
    n.sort(a)[0:3]
    n.sort(a, axis=0)[0]
    n.argsort(a)[2]
    n.argsort(a)[::-1][-3:]
    a = n.ones(1)
    n.sort(a)[2]
";
    assert_reports(
        SORT,
        source,
        &[
            ("n.sort(a)[0]", Some(Unsafe)),
            ("n.sort(a)[-1]", Some(Unsafe)),
            ("n.sort(a)[:5]", Some(Unsafe)),
            ("n.sort(a)[-5:]", Some(Unsafe)),
            ("n.sort(a)[::-1][:5]", Some(Unsafe)),
            ("a[n.argsort(a)]", Some(Unsafe)),
            ("n.argsort(a)[0]", Some(Unsafe)),
            ("n.argsort(a)[-1]", Some(Unsafe)),
            ("n.argsort(a)[:5]", None),
            ("n.argsort(a)[-5:]", None),
            ("n.argsort(a)[::-1][:5]", None),
            ("n.argsort(a)[-5:][::-1]", None),
            ("n.argsort(n.argsort(a))", None),
            ("n.sort(a)[-2]", Some(Unsafe)),
            ("n.sort(a)[2]", Some(Unsafe)),
        ],
    );
}

#[test]
fn guarded_partition_still_needs_exact_values() {
    let source = r"
import numpy as np
a = np.ones(4)
assert a.size > 2
np.sort(a)[2]
a[0] = -0.0
np.sort(a)[-2]
";
    assert_reports(
        SORT,
        source,
        &[
            ("np.sort(a)[2]", Some(Safe)),
            ("np.sort(a)[-2]", Some(Unsafe)),
        ],
    );
}

#[test]
fn norm_and_products_do_not_double_report_or_duplicate_side_effects() {
    let source = r"
import numpy as n
def f(x, y):
    a = n.ones(5)
    b = n.zeros(5)
    n.sum(a * b)
    c = n.ones(5)
    n.sum(c**2)
    d = n.ones(5)
    n.sqrt(n.sum(d**2))
    n.sqrt(n.sum(x*x))
    n.sqrt(n.sum(n.square(x)))
    n.sqrt((x**2).sum())
    n.sqrt((x*x).sum())
    n.sqrt(n.sum(x*y))
    n.sum(n.square(x))
    n.mean((x-y)**2)
    n.sum(x.conj()*y)
    n.sum(x*n.isfinite(y))
    n.sum(x[:,None]*y)
    n.sum(x*3)
    n.sum(get()**2)
    n.sum(x*y,axis=0)
";
    assert_reports(
        SUM,
        source,
        &[
            ("n.sum(a * b)", Some(Safe)),
            ("n.sum(c**2)", Some(Safe)),
            ("n.sum(x*y)", Some(Unsafe)),
            ("n.sum(n.square(x))", Some(Unsafe)),
            ("n.mean((x-y)**2)", None),
        ],
    );
    assert_reports(
        NORM,
        source,
        &[
            ("n.sqrt(n.sum(d**2))", Some(Safe)),
            ("n.sqrt(n.sum(x*x))", Some(Unsafe)),
            ("n.sqrt(n.sum(n.square(x)))", Some(Unsafe)),
            ("n.sqrt((x**2).sum())", Some(Unsafe)),
            ("n.sqrt((x*x).sum())", Some(Unsafe)),
        ],
    );
}

#[test]
fn rounding_layout_dtype_broadcast_and_aliasing_are_not_safe() {
    let source = r"
import numpy as np
x = np.array([np.nan, np.inf, -0.0])
y = np.ones(3, dtype=np.float32)
z = np.ones(3, dtype=custom)
a = np.ones(1)
b = np.ones(4)
c = alias = np.ones(3)
alias[0] = np.inf
d = np.ones(3)
d[0] = np.nan
np.sum(x**2)
np.sum(y**2)
np.sum(z**2)
np.sum(a*b)
np.sum(c**2)
np.sum(d**2)
np.sqrt(np.sum(x**2))
np.sqrt(np.sum(b.T**2))
";
    for (rule, count) in [(SUM, 6), (NORM, 2)] {
        let diagnostics = findings(rule, source);
        assert_eq!(diagnostics.len(), count);
        assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    }
}

#[test]
fn einsum_distinguishes_chain_from_quadratic_and_checks_dimensions() {
    let source = r#"
import numpy as n
a = n.ones((3,2))
b = n.eye(2)
n.einsum("ij,jk,ik->i", a,b,a)
c = n.ones((2,1))
n.einsum("ij,jk,ik->i", a,c,a)
n.einsum("ij,jk,kl->il", a,b,(c),)
n.einsum("ij,jk,kl->il", a,b,c,optimize=False)
n.einsum("ij,jk,ki->", a,b,c)
n.einsum("ij,jk,ik->i", a,unknown,a)
"#;
    assert_reports(
        EINSUM,
        source,
        &[
            (r#"n.einsum("ij,jk,ik->i", a,b,a)"#, Some(Safe)),
            (r#"n.einsum("ij,jk,ik->i", a,c,a)"#, Some(Unsafe)),
            (r#"n.einsum("ij,jk,kl->il", a,b,(c),)"#, Some(Unsafe)),
        ],
    );
    let (fixed, _) = apply_fixes(source, &findings(EINSUM, source), true);
    assert!(fixed.contains("n.sum((a @ b) * a, axis=1)"));
    assert!(fixed.contains("(c), optimize=True,"));
}

#[test]
fn indexed_loop_checks_generator_bindings_and_retains_item_and_alias() {
    let source = r"
import numpy as xp
def f(values, mapping):
    m = xp.asarray(values,dtype=float)
    n = m.shape[0]
    cols = tuple(range(n))
    sum(m[i,cols[i]].item() for i in range(n))
    sum(m[i,cols[i]] for i in range(n))
    a = xp.zeros((2,2))
    j = [0,1]
    sum(a[i,j[i]] for i in range(2))
    sum(a[i,j[i]] for i in range(2) if i)
    sum(a[i,mapping[i]] for i in range(2))
    sum(a[i,j[i]] for i in range(True))
    sum(a[i,j[i]] for i in range(get()))
    sum(a[i,j[i+1]] for i in range(2))
";
    assert_reports(
        LOOP,
        source,
        &[
            ("sum(m[i,cols[i]].item() for i in range(n))", Some(Unsafe)),
            ("sum(a[i,j[i]] for i in range(2))", Some(Unsafe)),
        ],
    );
    let (fixed, _) = apply_fixes(source, &findings(LOOP, source), true);
    assert!(
        fixed.contains("m[xp.arange(n), cols[:n]].sum().item()"),
        "{fixed}"
    );
    assert!(fixed.contains("a[xp.arange(2), j[:2]].sum()"));
}

#[test]
fn where_masks_and_position_selections() {
    let source = r"
import numpy as n
x = n.ones(3)
flag = x > 0
n.where(x>0,True,False)
n.where(x>0,1,0)
n.where(x<=0,0.0,x)
n.arange(len(x))[x>0]
n.arange(x.size)[x>0]
n.arange(x.shape[0])[x>0]
n.where(flag,1.0,0.0)
n.where(flag,0.0,1.0)
n.where(x>=0,0.0,1.0)
n.where(n.array([True,False]),0.0,1.0)
n.where(unknown,0.0,1.0)
n.where(True,0.0,1.0)
n.arange(len(x))[x is None]
";
    assert_reports(
        WHERE,
        source,
        &[
            ("n.where(x>0,True,False)", Some(Unsafe)),
            ("n.where(x>0,1,0)", Some(Unsafe)),
            ("n.where(x<=0,0.0,x)", Some(Unsafe)),
            ("n.arange(len(x))[x>0]", Some(Unsafe)),
            ("n.arange(x.size)[x>0]", Some(Unsafe)),
            ("n.arange(x.shape[0])[x>0]", Some(Unsafe)),
            ("n.where(flag,1.0,0.0)", Some(Unsafe)),
            ("n.where(flag,0.0,1.0)", Some(Unsafe)),
            ("n.where(x>=0,0.0,1.0)", Some(Unsafe)),
            ("n.where(n.array([True,False]),0.0,1.0)", Some(Safe)),
        ],
    );
}

#[test]
fn integer_conversion_proves_a_scalar_index_but_an_annotation_does_not() {
    let source = r"
import numpy as np
def cheapest(n: int, index: int):
    prices = np.linspace(0.0, 1.0, n)
    best = int(prices.argmin())
    return float(prices[best]), float(prices[best] * 2), float(prices[index])
def shadow(int):
    prices = np.ones(3)
    best = int(prices.argmin())
    return float(prices[best])
";
    assert_reports(
        FLOAT,
        source,
        &[
            ("float(prices[best])", Some(Unsafe)),
            ("float(prices[best] * 2)", Some(Unsafe)),
        ],
    );
}

#[test]
fn scalar_precision_and_builtin_conversions() {
    let source = r#"
import numpy as n
import pandas as pd
from numpy.typing import NDArray
def f(s: pd.Series, name: str, a: NDArray[n.float32], bare: n.ndarray, unknown, k: int):
    x = n.zeros(5)
    float(x[0])
    float(-x[0])
    float(x[1]*2)
    float(x.std())
    float(n.nanquantile(x,0.5))
    float(n.sqrt(x[0]))
    float(x[0]/k)
    float(n.linalg.norm(x))
    int(x.shape[0])
    int(s.nunique())
    str(name.upper())
    str(f"{name}!")
    bool(name.startswith('x'))
    bool(s.empty)
    bool(name in ['x'])
    bool(any([name]))
    float(x[k])
    float(x[True])
    ints = n.array([1,2])
    float(ints[0])
    float(n.sqrt(ints[0]))
    float(ints[0]*2)
    float([1,2].mean())
    int(x.shape[slice(1)])
    float(a[0])
    float(a.mean())
    rng = n.random.default_rng()
    draws = rng.standard_normal(10, dtype=n.float32)
    float(draws.mean())
    float(unknown.mean())
    float(bare.std())
    float(x.mean(axis=0))
    float(n.mean(x,0))
    float(n.mean(x,weights=w))
    float(n.sqrt(x))
    float(x[0]+unknown)
    float(x[0:1])
    keep: float = float(x[0])
    int(True)
    int(unknown.size)
    int(x.argmax())
    bool(x[0]<1)
    bool(unknown.exists())
    str(unknown.strip())
def annotated() -> float:
    x = n.ones(4)
    return float(x.mean()) + float(x[0])
"#;
    assert_reports(
        FLOAT,
        source,
        &[
            ("float(x[0])", Some(Unsafe)),
            ("float(-x[0])", Some(Unsafe)),
            ("float(x[1]*2)", Some(Unsafe)),
        ],
    );
    assert_reports(
        CONVERSION,
        source,
        &[
            ("float(x.std())", Some(Unsafe)),
            ("float(n.nanquantile(x,0.5))", Some(Unsafe)),
            ("float(n.sqrt(x[0]))", Some(Unsafe)),
            ("float(x[0]/k)", None),
            ("float(n.linalg.norm(x))", Some(Unsafe)),
            ("int(x.shape[0])", Some(Unsafe)),
            ("int(s.nunique())", Some(Unsafe)),
            ("str(name.upper())", Some(Unsafe)),
            (r#"str(f"{name}!")"#, Some(Unsafe)),
            ("bool(name.startswith('x'))", Some(Unsafe)),
            ("bool(s.empty)", Some(Unsafe)),
            ("bool(name in ['x'])", Some(Safe)),
            ("bool(any([name]))", Some(Safe)),
        ],
    );
}

#[test]
fn shadowed_or_ambiguous_names_do_not_supply_evidence() {
    let source = r"
import numpy as np
from numpy.typing import NDArray
def f(np, float, bool, a: NDArray[np.float32] | NDArray[np.float64]):
    float(a.mean())
    bool(not a)
    np.sort(a)[0]
    np.sqrt(np.sum(a**2))
    np.where(a>0, True, False)
    np.einsum('ij,jk,kl->il',a,a,a)
def g(x: NDArray[np.float64] | NDArray[np.float32]):
    float(x.mean())
";
    for rule in [CONVERSION, FLOAT, SORT, SUM, NORM, WHERE, EINSUM] {
        assert_reports(rule, source, &[]);
    }
    let mixed = "import numpy as n\nimport torch\na=n.ones(4)\nfloat(a[0])\nfloat(a.mean())\n";
    for rule in [CONVERSION, FLOAT] {
        assert_reports(rule, mixed, &[]);
    }
}

#[test]
fn parallel_cli_preserves_evidence_and_fix_order() {
    let workspace = super::super::TempWorkspace::new("arrays");
    let source = r"
import numpy as n
a = n.ones(4)
n.sum(a**2)
n.sort(a)[-1]
n.where(a>0,1.0,0.0)
float(a[0])
bool(not a.size)
";
    for name in ["a.py", "b.py", "c.py"] {
        workspace.write(name, source);
    }
    let rules = [SUM, SORT, WHERE, FLOAT, CONVERSION].join(",");
    let run = |jobs| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_xpx"))
            .current_dir(workspace.path())
            .args([
                "check", "--format", "json", "--jobs", jobs, "--select", &rules, ".",
            ])
            .output()
            .expect("check");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        output.stdout
    };
    let serial = run("1");
    assert_eq!(serial, run("4"));
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&serial).expect("JSON findings");
    assert_eq!(rows.len(), 15);
    for row in rows {
        assert_eq!(row["evidence"][0]["kind"], "type");
        assert_eq!(row["evidence"][0]["uncertainty"], "none");
    }
}

#[test]
fn no_edits_in_source_observing_contexts_or_across_comments() {
    let source = r#"
from __future__ import annotations
import numpy as np
x = np.ones(3)
a: bool(not flag)
b: np.sum(x**2)
f"{bool(not flag)=}"
t"{bool(not flag)}"
bool( # explain
    not flag)
np.sum( # explain
    x**2)
"#;
    for (rule, count) in [(CONVERSION, 4), (SUM, 2)] {
        let reports = findings(rule, source);
        assert_eq!(reports.len(), count, "{reports:?}");
        assert!(reports.iter().all(|d| d.fix.is_none()), "{reports:?}");
    }
}
