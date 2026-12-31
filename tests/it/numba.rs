use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, RuleSet, Severity};

fn run(source: &str) -> Vec<Diagnostic> {
    let rules =
        RuleSet::from_selectors(&["numba/prange-without-parallel".to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

#[track_caller]
fn assert_hits(source: &str, expected_spans: &[&str]) -> Vec<Diagnostic> {
    let diags = run(source);
    let actual: Vec<&str> = diags.iter().map(|d| &source[d.range]).collect();
    assert_eq!(actual, expected_spans, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, "numba/prange-without-parallel");
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[track_caller]
fn assert_clean(source: &str) {
    let diags = run(source);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

#[test]
fn spans_aliases_submodules_and_advice_variants() {
    let diags = assert_hits(
        r"
import numba as nb
from numba import njit as nj, prange as p
from numba.core.decorators import njit as core_njit
from numba.misc.special import prange as special_prange

@nb.jit
def unit_step(n):
    for i in nb.prange(0, n, 1):
        pass

@nj()
def step_two(n):
    for i in p(0, n, 2):
        pass

@core_njit(inline='never')
def shadowed_range(n, range):
    for i in special_prange(n):
        pass

class Kernel:
    @staticmethod
    @nj(fastmath=True)
    def shadowed_and_step(n, step, range):
        for i in p(0, n, step):
            pass
",
        &[
            "nb.prange(0, n, 1)",
            "p(0, n, 2)",
            "special_prange(n)",
            "p(0, n, step)",
        ],
    );

    // Unshadowed range + constant step 1: suggests range and guarded parallel=True.
    assert!(diags[0].message.contains("Use range"));
    assert!(diags[0].message.contains("parallel=True"));
    assert!(diags[0].message.contains("loop support"));

    // Unshadowed range + step != 1: suggests range, explains step-1 limit without prescribing parallel=True.
    assert!(diags[1].message.contains("Use range"));
    assert!(!diags[1].message.contains("parallel=True"));
    assert!(diags[1].message.contains("step of 1"));

    // Shadowed range + default step: omits range recommendation, keeps guarded parallel=True.
    assert!(!diags[2].message.contains("Use range"));
    assert!(!diags[2].message.contains("like range"));
    assert!(diags[2].message.contains("parallel=True"));

    // Shadowed range + dynamic step: factual only (neither range nor parallel=True).
    assert!(!diags[3].message.contains("Use range"));
    assert!(!diags[3].message.contains("like range"));
    assert!(!diags[3].message.contains("parallel=True"));
    assert!(diags[3].message.contains("step of 1"));
}

#[test]
fn excludes_parallel_options_inline_policies_and_large_decorator_stacks() {
    for decorator in [
        "@njit(parallel={'prange': True, 'comprehension': False})",
        "@njit(parallel={'prange': False})",
        "@njit(fastmath=True, **OPTS)",
        "@njit(inline='always', parallel=False)",
        "@njit(inline=my_cost_model)",
        "@custom_parallel_wrapper",
    ] {
        let source = format!(
            "from numba import njit, prange\nOPTS = {{}}\n{decorator}\ndef f(n):\n    for i in prange(n):\n        pass\n"
        );
        assert_clean(&source);
    }

    for source in [
        "from numba import cuda, prange\n@cuda.jit\ndef f(n):\n    for i in prange(n):\n        pass\n",
        "import numba\nfor i in numba.prange(10):\n    pass\n",
        "import numba\nfrom cython.parallel import prange\n@numba.njit\ndef f(n):\n    for i in prange(n):\n        pass\n",
        "from numba import njit, prange\n@njit\nasync def f(n):\n    for i in prange(n):\n        pass\n",
    ] {
        assert_clean(source);
    }

    // Stacked decorator chains past the supported bound stay O(N) without rescanning.
    let stack = "@wrap\n".repeat(10);
    let deep = format!(
        "from numba import njit, prange\n{stack}@njit\ndef f(n):\n    for i in prange(n):\n        pass\n"
    );
    assert_clean(&deep);
}

#[test]
fn respects_defining_scope_class_mangling_shadowing_and_pep695() {
    // Nested scopes, parameter vs decorator scope, class sequential evaluation, own PEP 695 TP.
    assert_hits(
        r"
import numba
from numba import njit, prange

@njit(parallel=True)
def outer(n):
    @njit
    def inner(m):
        for i in prange(m):
            pass
    return inner(n)

@njit
def param_njit(njit, n):
    for i in prange(n):
        pass

@numba.njit
def param_numba(numba, n):
    for i in prange(n):
        pass

class C:
    prange = range
    @njit
    def method(self, n):
        for i in prange(n):
            pass
    njit = custom

@njit
def own_tp[njit](n):
    for i in prange(n):
        pass
",
        &[
            "prange(m)",
            "prange(n)",
            "prange(n)",
            "prange(n)",
            "prange(n)",
        ],
    );

    for source in [
        // Class name mangling on decorator and prange aliases
        "from numba import njit as __jit, prange\n_K__jit = __jit(parallel=True)\nclass K:\n    @staticmethod\n    @__jit\n    def run(n):\n        for i in prange(n):\n            pass\n",
        "from numba import njit, prange as __p\n_K__p = range\nclass K:\n    @staticmethod\n    @njit\n    def run(n):\n        for i in __p(n):\n            pass\n",
        // Nested parallel @njit inside serial @njit
        "from numba import njit, prange\n@njit\ndef outer(n):\n    @njit(parallel=True)\n    def inner(m):\n        for i in prange(m):\n            pass\n",
        // Enclosing function/class shadowing of decorator or prange
        "import numba\n@numba.njit\ndef f(numba, n):\n    for i in numba.prange(n):\n        pass\n",
        "from numba import njit, prange\ndef outer():\n    @njit\n    def inner(n):\n        for i in prange(n):\n            pass\n    njit = custom\n",
        "from numba import njit, prange\ndef outer():\n    class C:\n        @njit\n        def m(self, n):\n            for i in prange(n):\n                pass\n    njit = custom\n",
        "from numba import njit, prange\nclass C:\n    njit = custom\n    @njit\n    def m(self, n):\n        for i in prange(n):\n            pass\n",
        // Local prange, wildcard import, global rebind, PEP 695 shadowing
        "import numba\ndef prange(n):\n    return range(n)\n@numba.njit\ndef f(n):\n    for i in prange(n):\n        pass\n",
        "from numba import njit, prange\n@njit\ndef f(n):\n    for i in prange(n):\n        pass\n    prange = range\n",
        "from compat import *\nfrom numba import njit, prange\n@njit\ndef f(n):\n    for i in prange(n):\n        pass\n",
        "from numba import njit, prange as p\ndef swap():\n    global p\n    p = range\n@njit\ndef f(n):\n    for i in p(n):\n        pass\n",
        "from numba import njit, prange\n@njit\ndef f[prange](n):\n    for i in prange(n):\n        pass\n",
        "from numba import njit, prange\nclass C[njit]:\n    @njit\n    def m[njit](self, n):\n        for i in prange(n):\n            pass\n",
        "from numba import njit, prange\nclass C[prange]:\n    @njit\n    def m(self, n):\n        for i in prange(n):\n            pass\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn decorators_distinguish_class_locals_from_enclosing_scopes() {
    assert_hits(
        r"
from numba import njit, prange
j = njit(parallel=True)
def outer():
    from numba import njit as j
    class Parallel:
        @staticmethod
        @j
        def f(n):
            for i in prange(n): pass
        j = None
    class Serial:
        @staticmethod
        @j
        def f(m):
            for i in prange(m): pass

class Outer:
    njit = None
    class Nested:
        @staticmethod
        @njit
        def f(k):
            for i in prange(k): pass

class Conditional:
    if False:
        from numba import njit as j
    @j
    def f(n):
        for i in prange(n): pass

class Local:
    from numba import njit as j
    @j
    def f(size):
        for i in prange(size): pass
",
        &["prange(m)", "prange(k)", "prange(size)"],
    );
}

#[test]
fn requires_one_current_import_for_both_decorator_and_iterator() {
    for name in ["njit", "prange"] {
        assert_clean(&format!(
            "from numba import njit, prange\nfrom numba import {name}\n@njit\ndef f(n):\n    for i in prange(n): pass\n"
        ));
    }
}
