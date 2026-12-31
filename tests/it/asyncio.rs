use std::fmt::Write as _;
use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{RuleSet, Severity};

fn check_rule(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

fn spans<'a>(source: &'a str, diags: &[Diagnostic]) -> Vec<&'a str> {
    diags.iter().map(|d| &source[d.range]).collect()
}

// ---------------------------------------------------------------------------
// asyncio/run-in-async
// ---------------------------------------------------------------------------

#[test]
fn run_in_async_reports_spec_positive_and_pack_selector() {
    let source = r"import asyncio

async def handle(client):
    await asyncio.sleep(0)
    return asyncio.run(client.fetch(), debug=True)
";
    let diags = check_rule("asyncio/run-in-async", source);
    assert_eq!(diags.len(), 1);
    let diag = &diags[0];
    assert_eq!(diag.rule.id, "asyncio/run-in-async");
    assert_eq!(diag.severity, Severity::Error);
    assert!(diag.fix.is_none());
    assert_eq!(
        &source[diag.range],
        "asyncio.run(client.fetch(), debug=True)"
    );
    assert_eq!(
        diag.message,
        "asyncio.run cannot start inside a running event loop. Await this coroutine in the current loop."
    );

    let by_pack = RuleSet::from_selectors(&["asyncio".to_string()], &[]).unwrap();
    let pack_res = xpx::check_source(source, Path::new("example.py"), &by_pack);
    assert_eq!(pack_res.diagnostics.len(), 1);
}

#[test]
fn run_in_async_reports_import_variants_and_argument_shapes() {
    let source = r#"import asyncio as aio
from asyncio import run
from asyncio import run as launch
import asyncio.runners
from asyncio.runners import run as runner_run

async def variants(client, coro, factory, args, options):
    aio.run(client.fetch())
    run(main=coro, debug=False)
    launch(coro, loop_factory=factory)
    asyncio.runners.run(coro, **options)
    runner_run(coro)
    await aio.run(coro)
    aio.run()
    aio.run(*())
    runner_run(*args)
    aio.run(**{})
    aio.run(**{"debug": True})
    aio.run(debug=True)

async def local_and_forward(coro):
    import asyncio
    return asyncio.run(coro)

async def async_gen(coro):
    yield aio.run(coro)

class Service:
    async def run_task(self, coro):
        return aio.run(coro)
"#;
    let diags = check_rule("asyncio/run-in-async", source);
    assert_eq!(
        spans(source, &diags),
        vec![
            "aio.run(client.fetch())",
            "run(main=coro, debug=False)",
            "launch(coro, loop_factory=factory)",
            "asyncio.runners.run(coro, **options)",
            "runner_run(coro)",
            "aio.run(coro)",
            "asyncio.run(coro)",
            "aio.run(coro)",
            "aio.run(coro)",
        ]
    );

    let forward = r"async def handle(coro):
    return asyncio.run(coro)

import asyncio
";
    assert_eq!(
        spans(forward, &check_rule("asyncio/run-in-async", forward)),
        vec!["asyncio.run(coro)"]
    );
}

#[test]
fn run_in_async_respects_nearest_scope_and_execution_context() {
    let negatives = r#"import asyncio
import pytest

asyncio.run(top_level())

if __name__ == "__main__":
    asyncio.run(main())

def sync_fn(coro):
    return asyncio.run(coro)

@decorate(asyncio.run(setup()))
async def decorated(x=asyncio.run(default_val())):
    return x

def sync_outer(coro):
    @decorate(asyncio.run(setup()))
    async def inner(x=asyncio.run(default_val())):
        return await coro
    return inner

async def wrappers(coro, items):
    def inner_sync():
        return asyncio.run(coro)

    fn = lambda: asyncio.run(coro)
    lazy = (asyncio.run(c) for c in items)
    nested_lazy = ([asyncio.run(x) for x in row] for row in items)
    await asyncio.to_thread(asyncio.run, coro)
    with pytest.raises(RuntimeError):
        asyncio.run(coro)
    x: asyncio.run(coro) = 1
    type Alias = asyncio.run(coro)
    return inner_sync, fn, lazy, nested_lazy, x, Alias

class TopClass:
    value = asyncio.run(setup())
"#;
    assert!(
        check_rule("asyncio/run-in-async", negatives).is_empty(),
        "{:?}",
        check_rule("asyncio/run-in-async", negatives)
    );

    let positives = r"import asyncio

def sync_wrapper(coro):
    async def inner_async():
        return asyncio.run(coro)
    return inner_async

async def nested_eager(coro, items, aiter):
    @decorate(asyncio.run(setup()))
    def inner_sync(x=asyncio.run(default_val())):
        return asyncio.run(coro)

    fn = lambda x=asyncio.run(default_val()): asyncio.run(coro)
    a = [asyncio.run(c) for c in items]
    b = {asyncio.run(c) for c in items}
    c = {i: asyncio.run(x) for i, x in enumerate(items)}
    d = (x for x in asyncio.run(get_items()))
    e = (asyncio.run(x) async for x in aiter)

    class Local:
        eager = asyncio.run(class_body_coro)
        def sync_method(self):
            return asyncio.run(sync_method_coro)
        async def async_method(self):
            return asyncio.run(async_method_coro)

    return inner_sync, fn, a, b, c, d, e, Local
";
    let diags = check_rule("asyncio/run-in-async", positives);
    assert_eq!(
        spans(positives, &diags),
        vec![
            "asyncio.run(coro)",
            "asyncio.run(setup())",
            "asyncio.run(default_val())",
            "asyncio.run(default_val())",
            "asyncio.run(c)",
            "asyncio.run(c)",
            "asyncio.run(x)",
            "asyncio.run(get_items())",
            "asyncio.run(x)",
            "asyncio.run(async_method_coro)",
        ]
    );
}

#[test]
fn run_in_async_guards_shadowing_wildcards_rebinds_and_type_params() {
    let shadowed = r"import asyncio
import subprocess
from asyncio import run

async def param_shadow(asyncio, run, coro):
    asyncio.run(coro)
    run(coro)

async def local_shadow(coro):
    asyncio = Fake()
    asyncio.run(coro)

async def late_local_shadow(coro):
    run(coro)
    run = lambda c: c

async def comp_shadow(runners, coro):
    return [asyncio.run(coro) for asyncio in runners]

async def unrelated(runner, cmd, coro):
    runner.run(coro)
    subprocess.run(cmd)
    with asyncio.Runner() as r:
        r.run(coro)

async def pep695_shadow[asyncio](coro):
    return asyncio.run(coro)

class GenericBox[run]:
    async def method(self, coro):
        return run(coro)

async def nonlocal_rebind(coro):
    from asyncio import run as r
    def mutate():
        nonlocal r
        r = lambda c: c
    return r(coro)

async def cyclic(x):
    def f():
        return f()
    x = x.copy()
    return f, x
";
    assert!(
        check_rule("asyncio/run-in-async", shadowed).is_empty(),
        "{:?}",
        check_rule("asyncio/run-in-async", shadowed)
    );

    let wildcard = r"from compat import *
import asyncio

async def handle(coro):
    return asyncio.run(coro)
";
    assert!(check_rule("asyncio/run-in-async", wildcard).is_empty());

    let global_rebind = r"from asyncio import run as r

def mutate():
    global r
    r = lambda c: c

async def handle(coro):
    return r(coro)
";
    assert!(check_rule("asyncio/run-in-async", global_rebind).is_empty());

    let competing_import = r"try:
    from asyncio import run
except ImportError:
    from fallback import run

async def handle(coro):
    return run(coro)
";
    assert!(check_rule("asyncio/run-in-async", competing_import).is_empty());

    let mangled_alias = r"import asyncio as __aio

class Runner:
    async def handle(self, coro):
        return __aio.run(coro)
";
    assert!(check_rule("asyncio/run-in-async", mangled_alias).is_empty());

    let inner_import_beats_type_param = r"import asyncio

async def handle[asyncio](coro):
    import asyncio
    return asyncio.run(coro)
";
    assert_eq!(
        spans(
            inner_import_beats_type_param,
            &check_rule("asyncio/run-in-async", inner_import_beats_type_param)
        ),
        vec!["asyncio.run(coro)"]
    );
}

// ---------------------------------------------------------------------------
// asyncio/unawaited-gather
// ---------------------------------------------------------------------------

#[test]
fn unawaited_gather_span_qualified_messages_and_empty_work_skips() {
    let source = r"import asyncio
import asyncio.tasks

async def run(coros, kwargs):
    asyncio.gather(*coros)
    asyncio.gather(*coros, return_exceptions=True)
    asyncio.gather()
    asyncio.gather(return_exceptions=True)
    asyncio.gather(**kwargs)
    (asyncio.tasks.gather(*coros))

def callback(coros):
    asyncio.gather(*coros)
";
    let diags = check_rule("asyncio/unawaited-gather", source);
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, vec![5, 6, 10, 13]);
    assert!(
        diags
            .iter()
            .all(|d| d.severity == Severity::Warning && d.fix.is_none())
    );
    assert_eq!(&source[diags[0].range], "asyncio.gather(*coros)");
    assert_eq!(
        diags[0].message,
        "This discards the gather future. Await it in async code or save it for later and check the outcome."
    );
    assert_eq!(
        diags[1].message,
        "This discards the gather future. Await it in async code or save it for later, and inspect the returned results for exceptions."
    );
}

#[test]
fn unawaited_gather_non_golden_negative_controls() {
    let source = r"import asyncio
import pytest

async def ok(tasks, cb):
    annotated: object = asyncio.gather(*tasks)
    asyncio.gather(*tasks).add_done_callback(cb)
    pending = [asyncio.gather(*tasks)]
    deferred = lambda: asyncio.gather(*tasks)
    with pytest.raises(TypeError):
        asyncio.gather(123)
    return annotated, pending, deferred

def gen(tasks):
    yield asyncio.gather(*tasks)

class TestGather:
    def test_sync_error(self):
        with self.assertRaises(RuntimeError):
            asyncio.gather(1)
";
    assert!(check_rule("asyncio/unawaited-gather", source).is_empty());
}

#[test]
fn unawaited_gather_use_before_import_and_shadowing_guards() {
    let cases = [
        // Same-scope use before import (function with and without outer import, module, class)
        "def f(t):\n    asyncio.gather(t)\n    import asyncio\n",
        "import asyncio\ndef f(t):\n    asyncio.gather(t)\n    import asyncio\n",
        "asyncio.gather(t)\nimport asyncio\n",
        "import asyncio\nclass Late:\n    asyncio.gather(t)\n    import asyncio\n",
        // Wildcard, parameter, local, loop-carried, global/nonlocal, competing, del, relative
        "import asyncio\nfrom compat import *\nasync def f(t):\n    asyncio.gather(t)\n",
        "import asyncio\nasync def f(asyncio, t):\n    asyncio.gather(t)\n",
        "import asyncio\nasync def f(t):\n    for _ in range(2):\n        asyncio.gather(t)\n        asyncio = fake\n",
        "from asyncio import gather as g\ndef mut():\n    global g\n    g = other\nasync def f(t):\n    g(t)\n",
        "def outer(t):\n    from asyncio import gather as g\n    def mut():\n        nonlocal g\n        g = other\n    def inner():\n        g(t)\n",
        "if cond:\n    import asyncio\nelse:\n    import other as asyncio\nasync def f(t):\n    asyncio.gather(t)\n",
        "import asyncio\ndel asyncio\nasync def f(t):\n    asyncio.gather(t)\n",
        "import asyncio\ndef f(t):\n    from . import asyncio\n    asyncio.gather(t)\n",
        // PEP 695 type params, class-scope private mangling, class-only import, conditional builtin alias
        "import asyncio\nfrom asyncio import gather\nasync def f[gather](x: gather):\n    gather(x)\nclass C[asyncio]:\n    asyncio.gather(t)\n",
        "from asyncio import gather as __gather\nclass Runner:\n    async def run(self, t):\n        __gather(t)\n",
        "class Isolated:\n    import asyncio\n    async def method(self, t):\n        asyncio.gather(t)\n",
        "if cond:\n    from asyncio import gather as print\ndef log(x):\n    print(x)\n",
    ];
    for (idx, source) in cases.iter().enumerate() {
        assert!(
            check_rule("asyncio/unawaited-gather", source).is_empty(),
            "case {idx} should not report:\n{source}"
        );
    }

    // Internal double-underscore alias inside a class is not mangled by Python;
    // only leading-underscore private names (`__gather`) are mangled.
    let unmangled_double_underscore = r"from asyncio import gather as run__all

class C:
    async def run(self, t):
        run__all(t)
";
    assert_eq!(
        spans(
            unmangled_double_underscore,
            &check_rule("asyncio/unawaited-gather", unmangled_double_underscore)
        ),
        vec!["run__all(t)"]
    );

    // Deferred function defined before module-level import and method skipping class-body import
    let deferred_and_method = r"async def before_import(t):
    asyncio.gather(t)

import asyncio

class C:
    import asyncio
    async def method(self, t):
        asyncio.gather(t)
";
    let lines: Vec<usize> = check_rule("asyncio/unawaited-gather", deferred_and_method)
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![2, 9]);
}

#[test]
fn unawaited_gather_repeated_imports_and_calls_stay_accurate() {
    for n in [400, 1600] {
        let mut source = String::new();
        for _ in 0..n {
            source.push_str("import asyncio\n");
        }
        source.push_str("async def run(t):\n");
        for _ in 0..n {
            writeln!(source, "    asyncio.gather(t)").unwrap();
        }
        assert_eq!(check_rule("asyncio/unawaited-gather", &source).len(), n);
    }
}
