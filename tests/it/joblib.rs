use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{RuleSet, Severity};

fn check(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["joblib/undelayed-parallel-call".to_string()], &[])
        .expect("valid joblib rule selector");
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn undelayed_parallel_call_golden_fixture_spans_and_metadata() {
    let source = include_str!("../fixtures/curated/samples/joblib/undelayed_parallel_call.py");
    let diags = check(source);
    assert_eq!(diags.len(), 4, "{diags:?}");
    let expected_spans = [
        "delayed(commands[i]())",
        "delayed(factory(cfg))",
        "joblib.delayed(commands[0]())",
        "delayed(commands[0]())",
    ];
    for (diag, expected) in diags.iter().zip(expected_spans) {
        assert_eq!(diag.rule.id, "joblib/undelayed-parallel-call");
        assert_eq!(diag.severity, Severity::Error);
        assert!(diag.fix.is_none());
        assert_eq!(
            diag.message,
            "Parallel receives an uncalled delayed wrapper, not a task. Use delayed(f)(x) where f is the callable to run (or delayed(factory(cfg))(x) for a callable factory)."
        );
        assert_eq!(&source[diag.range], expected);
    }
}

#[test]
fn undelayed_parallel_call_aliases_and_call_forms() {
    let source = r"import joblib as jl
from joblib import Parallel as Par, delayed as dly
from joblib.parallel import Parallel as PSub, delayed as dSub

def run(commands):
    a = jl.Parallel(n_jobs=2)([jl.delayed(commands[0]()), dly(commands[1])()])
    b = Par(n_jobs=2)((dly(commands[0]()),))
    c = PSub(n_jobs=2)(iterable=[dSub(function=commands[0]())])
    with ctx() as other, Par(n_jobs=2) as pool:
        d = pool([dly(commands[0]())])
    e = pool.__call__([dly(commands[0]())])
    P = Par
    f = P(n_jobs=2)(dly(commands[0]()) for _ in range(1))
    return a, b, c, d, e, f

class UnconditionalClassLocals:
    runner = Par(n_jobs=2)
    a = runner(dly(int()) for _ in range(1))
    with Par(n_jobs=2) as pool:
        b = pool([dly(int())])
";
    let diags = check(source);
    assert_eq!(diags.len(), 8, "{diags:?}");
    let spans: Vec<&str> = diags.iter().map(|d| &source[d.range]).collect();
    assert_eq!(
        spans,
        [
            "jl.delayed(commands[0]())",
            "dly(commands[0]())",
            "dSub(function=commands[0]())",
            "dly(commands[0]())",
            "dly(commands[0]())",
            "dly(commands[0]())",
            "dly(int())",
            "dly(int())",
        ]
    );
}

#[test]
fn undelayed_parallel_call_edge_negatives() {
    let source = r"import pytest
from joblib import Parallel, delayed

def ok(commands, work, items, parallel):
    # Direct task triple containing a delayed call as the function element.
    a = Parallel(n_jobs=2)([(delayed(work()), (item,), {}) for item in items])
    # Untyped parameter named `parallel` must not be inferred as joblib.Parallel.
    b = parallel(delayed(commands[0]()) for _ in items)
    # Argument to delayed is not itself a call.
    c = Parallel(n_jobs=2)(delayed(work) for _ in items)
    # Delayed call in comprehension iter/if clause, not yielded element.
    d = Parallel(n_jobs=2)(delayed(work)(x) for x in delayed(items()))
    e = Parallel(n_jobs=2)(delayed(work)(x) for x in items if delayed(work()))
    # Passed to Parallel constructor keywords, not Parallel(...)(tasks).
    f = Parallel(backend=[delayed(work())])
    # Intentional error test inside pytest.raises.
    with pytest.raises(TypeError):
        Parallel(n_jobs=2)(delayed(commands[0]()) for _ in items)
    # Other methods on a context-managed instance are not task submission.
    with Parallel() as pool:
        pool.dispatch_one_batch([delayed(work())])
    # Tuple-unpacked context manager target or other item in multi-item with.
    with ctx() as other, Parallel(n_jobs=2) as (x, y):
        other([delayed(work())])
        x([delayed(work())])
    return a, b, c, d, e, f

async def async_with_guard(work):
    async with Parallel(n_jobs=2) as pool:
        return pool([delayed(work())])
";
    let diags = check(source);
    assert!(diags.is_empty(), "{diags:?}");
}

#[test]
fn undelayed_parallel_call_shadowing_and_scope_guards() {
    let star_import = r"from joblib import Parallel, delayed
from compat import *

Parallel(n_jobs=2)(delayed(work()) for _ in range(2))
";
    assert!(check(star_import).is_empty());

    let shadowed = r"from joblib import Parallel, delayed

def shadow_delayed(delayed, work):
    return Parallel(n_jobs=2)(delayed(work()) for _ in range(2))

def shadow_parallel(Parallel, work):
    return Parallel(n_jobs=2)(delayed(work()) for _ in range(2))

def shadow_in_comp(wrappers, work):
    return Parallel(n_jobs=2)(delayed(work()) for delayed in wrappers)

def reassigned_runner(work, other):
    runner = Parallel(n_jobs=2)
    if other:
        runner = other
    return runner(delayed(work()) for _ in range(2))

def rebound_with_runner(work, other):
    with Parallel(n_jobs=2) as runner:
        pass
    runner = other
    return runner(delayed(work()) for _ in range(2))

def nonlocal_rebound(work, other):
    runner = Parallel(n_jobs=2)
    def mutate():
        nonlocal runner
        runner = other
    return runner(delayed(work()) for _ in range(2))
";
    assert!(check(shadowed).is_empty());

    let global_rebound = r"from joblib import Parallel, delayed

def hijack():
    global delayed
    delayed = lambda x: x

Parallel(n_jobs=2)(delayed(work()) for _ in range(2))
";
    assert!(check(global_rebound).is_empty());

    let type_params = r"from joblib import Parallel, delayed

runner = Parallel(n_jobs=2)
P = Parallel

def f[delayed](work):
    return Parallel(n_jobs=2)(delayed(work()) for _ in range(2))

def g[Parallel](work):
    return Parallel(n_jobs=2)(delayed(work()) for _ in range(2))

def h[runner](work):
    return runner(delayed(work()) for _ in range(2))

def k[P](work):
    return P(n_jobs=2)(delayed(work()) for _ in range(2))
";
    assert!(check(type_params).is_empty());
}

#[test]
fn undelayed_parallel_call_conditional_class_local_fallback_guards() {
    let conditional_assign_comp = r"from joblib import Parallel, delayed
p = list
class C:
    if False:
        p = Parallel()
    out = p(delayed(int()) for _ in range(1))
";
    assert!(check(conditional_assign_comp).is_empty());

    let conditional_assign_list = r"from joblib import Parallel, delayed
p = list
class C:
    if False:
        p = Parallel()
    out = p([delayed(int())])
";
    assert!(check(conditional_assign_list).is_empty());

    let conditional_with = r"from joblib import Parallel, delayed
p = list
class C:
    if False:
        with Parallel() as p:
            pass
    a = p([delayed(int())])
    b = p(delayed(int()) for _ in range(1))
";
    assert!(check(conditional_with).is_empty());

    let conditional_ctor_alias = r"from joblib import Parallel, delayed
P = lambda **_: list
class C:
    if False:
        P = Parallel
    a = P(n_jobs=2)(delayed(int()) for _ in range(1))
    b = P(n_jobs=2)([delayed(int())])
";
    assert!(check(conditional_ctor_alias).is_empty());

    let conditional_import_in_class = r"from joblib import delayed
Parallel = lambda **_: list
class C:
    if False:
        from joblib import Parallel
    a = Parallel(n_jobs=2)(delayed(int()) for _ in range(1))
    b = Parallel(n_jobs=2)([delayed(int())])
";
    assert!(check(conditional_import_in_class).is_empty());

    let mangled_alias = r"from joblib import Parallel, delayed as __d
class C:
    out = Parallel(n_jobs=2)([__d(int())])
";
    assert!(check(mangled_alias).is_empty());
}

#[test]
fn undelayed_parallel_call_comp_target_does_not_shadow_outer_parallel() {
    let source = r"from joblib import Parallel, delayed

def run(commands):
    a = Parallel(n_jobs=2)(delayed(commands[0]()) for Parallel in range(2))
    p = Parallel(n_jobs=2)
    b = p(delayed(p()) for p in commands)
    with Parallel(n_jobs=2) as q:
        c = q(delayed(q()) for q in commands)
    return a, b, c
";
    let diags = check(source);
    assert_eq!(diags.len(), 3, "{diags:?}");
}

#[test]
fn undelayed_parallel_call_no_recursion_on_cyclic_bindings() {
    let source = r"from joblib import Parallel, delayed

def f():
    return f()

def cyclic():
    p = p
    q = q.copy()
    a = p(delayed(f()) for _ in range(2))
    b = q(delayed(f()) for _ in range(2))
    return a, b
";
    assert!(check(source).is_empty());
}

#[test]
fn class_local_names_fall_back_to_globals_not_closure_bindings() {
    let source = r"from contextlib import suppress
from joblib import Parallel, delayed
p = list
P = lambda: list

def build():
    p = Parallel()
    P = Parallel
    class ListResult:
        p = p([delayed(int())])
    class GeneratorResult:
        p = p(delayed(int()) for _ in range(1))
    class Annotated:
        out = p([delayed(int())])
        p: object
    class Alias:
        runner = P()
        out = runner([delayed(int())])
        P = None

class Suppressed:
    with suppress(ZeroDivisionError), Parallel(n_jobs=1/0) as p:
        pass
    out = p([delayed(int())])
";
    assert!(check(source).is_empty());
}

#[test]
fn requires_one_current_binding_for_the_receiver_and_constructor() {
    let source = r"from joblib import Parallel, delayed
p = Parallel()
p([delayed(int())])
p = Parallel()
p([delayed(int())])
P = Parallel
P()([delayed(int())])
P = Parallel
P()([delayed(int())])
";
    assert!(check(source).is_empty());
}
