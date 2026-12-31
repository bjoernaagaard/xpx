use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{RuleSet, Severity};

const UNMANAGED: &str = "multiprocessing/unmanaged-pool";
const UNUSED: &str = "multiprocessing/unused-pool";
const MAIN_GUARD: &str = "multiprocessing/pool-without-main-guard";
const MAIN_GUARD_MSG: &str = "Importing this module can start workers again under spawn or forkserver. Guard pool creation and use under `if __name__ == \"__main__\":`, leaving worker definitions importable at module scope.";
const JOIN: &str = "multiprocessing/join-before-queue-get";

fn run(source: &str, selector: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[selector.into()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("workers.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

#[track_caller]
fn warns_rule(selector: &str, source: &str, constructor: &str, expected_msg: &str) {
    let diagnostics = run(source, selector);
    assert_eq!(diagnostics.len(), 1, "{source}\n{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(&source[diagnostic.range], constructor);
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert!(
        diagnostic.message.contains(expected_msg),
        "{}",
        diagnostic.message
    );
    assert!(diagnostic.fix.is_none());
}

#[track_caller]
fn quiet_rule(selector: &str, source: &str) {
    let diagnostics = run(source, selector);
    assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
}

#[track_caller]
fn warns(source: &str, constructor: &str) {
    warns_rule(UNMANAGED, source, constructor, "close and join");
}

#[track_caller]
fn quiet(source: &str) {
    quiet_rule(UNMANAGED, source);
}

const PRODUCER: &str = "import multiprocessing as mp

def send(out):
    out.put(1)

def run():
    q = mp.Queue()
    p = mp.Process(target=send, args=(q,))
    p.start()
    p.join()
    result = q.get()
";

#[test]
fn join_warns_once_on_the_blocking_call_without_reordering_it() {
    for source in [
        include_str!("../fixtures/curated/samples/multiprocessing/join_before_queue_get.py"),
        PRODUCER,
        "from multiprocessing import Process as Child, SimpleQueue as Pipe

def send(data, output, /):
    payload = encode(data)
    output.put(payload)

def run(data):
    q: object = Pipe()
    p: object = Child(None, send, 'worker', (data, q))
    p.start()
    log('waiting')
    p.join()
    return q.get()",
        "from multiprocessing import get_context as context
ctx = context('spawn')
def send(out): out.put(b'payload')
def run():
    q = ctx.Queue(2)
    p = ctx.Process(args=(q,), target=send)
    p.start(); p.join(); data = q.get(timeout=5)
    p.close(); q.close(); q.join_thread()",
        "import multiprocessing as mp
def send(out): out.put(1)
q = mp.get_context('spawn').SimpleQueue()
p = mp.get_context('spawn').Process(target=send, args=(q,))
p.start(); p.join(); q.get()",
    ] {
        let diagnostics = run(source, JOIN);
        assert_eq!(diagnostics.len(), 1, "{source}");
        let diagnostic = &diagnostics[0];
        assert_eq!(&source[diagnostic.range], "p.join()");
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert!(diagnostic.message.contains("can block"));
        assert!(diagnostic.message.contains("handle producer failure"));
        assert!(diagnostic.fix.is_none());
    }
}

#[test]
fn join_with_literal_none_still_blocks_before_receiving() {
    for join in ["p.join(None)", "p.join(timeout=None)"] {
        let source = PRODUCER
            .replace("p.join()", join)
            .replace("result = q.get()", "print(q.get())");
        let diagnostics = run(&source, JOIN);
        assert_eq!(diagnostics.len(), 1, "{source}");
        assert_eq!(&source[diagnostics[0].range], join);
    }
}

#[test]
fn join_needs_ordered_unaliased_operations_in_the_same_suite() {
    for (original, replacement) in [
        ("p.start()", "other.start()"),
        ("p.start()", "if ready: p.start()"),
        ("p.start()", "p.start(); p.terminate()"),
        ("p.start()", "alias = p; alias.start()"),
        ("p.join()", "other.join()"),
        ("p.join()", "p.join(1)"),
        ("p.join()", "p.join(timeout=1)"),
        ("p.join()", "if ready: p.join()"),
        ("p.join()", "q.get(); p.join()"),
        ("p.join()", "p.join()\n    if done: return"),
        ("p.join()", "p = other; p.join()"),
        ("p.join()", "p.join(); q = other"),
        ("p.join()", "q.cancel_join_thread(); p.join()"),
        ("result = q.get()", "if ready: result = q.get()"),
        ("result = q.get()", "result = other.get()"),
        ("result = q.get()", "callback = lambda: q.get()"),
        ("p.start()", "consume_elsewhere(q); p.start()"),
        ("p.start()", "alias = q; p.start()"),
        (
            "p.start()",
            "p.start(); other = mp.Process(target=drain, args=(q,))",
        ),
        (
            "result = q.get()",
            "result = q.get()\n    def drain(): return q.get()",
        ),
        ("q = mp.Queue()", "q = mp.Manager().Queue()"),
        ("q = mp.Queue()", "q = mp.get_context('fork').Queue()"),
        ("mp.Process", "mp.get_context('spawn').Process"),
        ("q = mp.Queue()", "q = factory()"),
        ("def run():\n    q = mp.Queue()", "def run(q):"),
    ] {
        let source = PRODUCER.replace(original, replacement);
        assert!(run(&source, JOIN).is_empty(), "{source}");
    }
}

#[test]
fn join_requires_an_unconditional_send_through_the_right_parameter() {
    for body in [
        "if ready: out.put(1)",
        "if not ready: return\n    out.put(1)",
        "ready and out.put(1)",
        "out.put(1); out.cancel_join_thread()",
        "out = other; out.put(1)",
        "alias = out; alias.put(1)",
        "out.put(1); yield 2",
        "def inner(): out.put(1)",
        "return send(out)",
    ] {
        let source = PRODUCER.replace("out.put(1)", body);
        assert!(run(&source, JOIN).is_empty(), "{source}");
    }
    for (original, replacement) in [
        ("def send", "async def send"),
        ("def send", "@wrapper\ndef send"),
        ("target=send", "target=external"),
        ("args=(q,)", "args=(*extra, q)"),
        ("args=(q,)", "args=(q,), **options"),
        ("def send(out)", "def send(first, out=None)"),
        ("def send(out)", "def send(out, required)"),
        ("def send(out)", "def send(*, out)"),
        ("def send(out)", "def send(out, *, required)"),
        ("args=(q,)", "args=(q,), kwargs={'out': other}"),
    ] {
        let source = PRODUCER.replace(original, replacement);
        assert!(run(&source, JOIN).is_empty(), "{source}");
    }
}

#[test]
fn join_rejects_shadowed_constructors_contexts_and_targets() {
    for prefix in [
        "from compat import *\ndef run():",
        "def run(mp):",
        "def run[mp]():",
        "def run[send]():",
        "def run(send):",
        "def run():\n    mp.Process = custom",
        "def run():\n    setattr(mp, 'Queue', proxy)",
        "def replace():\n    global mp\n    mp = other\ndef run():",
        "def replace():\n    global send\n    send = other\ndef run():",
        "def run():\n    import multiprocessing.dummy as mp",
        "def run():\n    mp = mp.copy()",
        "def f(): return f()\ndef run():\n    mp = f()",
    ] {
        let source = PRODUCER.replace("def run():", prefix);
        assert!(run(&source, JOIN).is_empty(), "{source}");
    }
    let source = PRODUCER.replace("mp.", "ctx.").replace(
        "def run():",
        "ctx = mp.get_context()\nctx = other\ndef run():",
    );
    assert!(run(&source, JOIN).is_empty(), "{source}");
    for override_case in [
        "import multiprocessing as mp
mp.get_context = FakeGetContext
def send(out): out.put(1)
def run():
    ctx = mp.get_context('spawn')
    q = ctx.Queue()
    p = ctx.Process(target=send, args=(q,))
    p.start(); p.join(); q.get()",
        "import multiprocessing as mp
setattr(mp, 'get_context', FakeGetContext)
def send(out): out.put(1)
def run():
    q = mp.get_context('spawn').Queue()
    p = mp.get_context('spawn').Process(target=send, args=(q,))
    p.start(); p.join(); q.get()",
        "import multiprocessing as mp
def send(out): out.put(1)
def run():
    q = mp.Queue()
    p = mp.Process(target=send, args=(q,))
    p.start(); p.join(); q.get()
mp.Process = FakeProcess
run()",
        "import multiprocessing as mp
def send(out): out.put(1)
def run():
    q = mp.Queue()
    p = mp.Process(target=send, args=(q,))
    p.start(); p.join(); q.get()
def patch():
    mp.Queue = FakeQueue",
    ] {
        assert!(run(override_case, JOIN).is_empty(), "{override_case}");
    }
}

#[test]
fn unused_pool_warns_on_the_constructor_without_dropping_argument_effects() {
    for (source, constructor) in [
        (
            include_str!("../fixtures/curated/samples/multiprocessing/unused_pool.py"),
            "mp.Pool(processes=workers)",
        ),
        (
            "import sys\nimport multiprocessing as mp\nif __name__ == '__main__':\n    p = mp.Pool(int(sys.argv[1]))",
            "mp.Pool(int(sys.argv[1]))",
        ),
        (
            "from multiprocessing import Pool as Workers\nif __name__ == '__main__':\n    p: object = Workers(count())",
            "Workers(count())",
        ),
        (
            "import multiprocessing as mp\nif '__main__' == __name__:\n    p = mp.get_context('spawn').Pool(processes=args.nbr_workers)",
            "mp.get_context('spawn').Pool(processes=args.nbr_workers)",
        ),
        (
            "from multiprocessing import get_context as context\nctx = context('fork')\nif __name__ == '__main__':\n    p = ctx.Pool()",
            "ctx.Pool()",
        ),
    ] {
        let diagnostics = run(source, UNUSED);
        assert_eq!(diagnostics.len(), 1, "{source}");
        let diagnostic = &diagnostics[0];
        assert_eq!(&source[diagnostic.range], constructor);
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert!(diagnostic.message.contains("Remove the unused pool"));
        assert!(diagnostic.message.contains("side effects"));
        assert!(diagnostic.fix.is_none());
        quiet(source);
    }
}

#[test]
fn unused_pool_requires_a_direct_top_level_main_guard() {
    for body in [
        "p = Pool(2)",
        "from multiprocessing import get_context as context\nctx = context('fork')\np = ctx.Pool()",
        "def start():\n    p = Pool()",
        "class Workers:\n    p = Pool()",
        "if enabled:\n    p = Pool()",
        "if __name__ == '__main__': pass\nelse:\n    p = Pool()",
        "__name__ = other\nif __name__ == '__main__':\n    p = Pool()",
        "if False:\n    if __name__ == '__main__':\n        p = Pool()",
        "try:\n    if __name__ == '__main__':\n        p = Pool()\nexcept OSError: pass",
        "if __name__ == '__main__':\n    try: p = Pool()\n    except OSError: pass",
    ] {
        let source = format!("from multiprocessing import Pool\n{body}");
        assert!(run(&source, UNUSED).is_empty(), "{source}");
    }
}

#[test]
fn unused_pool_allows_for_indirect_namespace_reads() {
    for (import, use_pool) in [
        ("from builtins import globals as g", "g()['p'].apply(f)"),
        ("import builtins", "builtins.globals()['p'].apply(f)"),
        ("import builtins as b", "b.locals()['p'].apply(f)"),
        (
            "from builtins import exec as run_code",
            "run_code('p.apply(f)')",
        ),
        ("import sys", "sys.modules[__name__].p.apply(f)"),
        (
            "import sys as runtime",
            "runtime.modules[__name__].p.apply(f)",
        ),
        (
            "from sys import modules as loaded",
            "loaded[__name__].p.apply(f)",
        ),
    ] {
        let source = format!(
            "import multiprocessing as mp\n{import}\nif __name__ == '__main__':\n    p = mp.Pool(2)\n    {use_pool}"
        );
        assert!(run(&source, UNUSED).is_empty(), "{source}");
    }
}

#[test]
fn unused_and_unmanaged_advice_are_mutually_exclusive() {
    let source = "from multiprocessing import Pool
if __name__ == '__main__':
    idle = Pool(2)
    busy = Pool(4)
    busy.map(abs, xs)";
    let diagnostics = run(source, "multiprocessing");
    let actual: Vec<_> = diagnostics
        .iter()
        .map(|d| (d.rule.id, &source[d.range]))
        .collect();
    assert_eq!(actual, [(UNUSED, "Pool(2)"), (UNMANAGED, "Pool(4)")]);
}

#[test]
fn unused_pool_needs_an_unread_unexported_module_binding() {
    for body in [
        "with Pool() as p: pass",
        "obj.p = Pool()",
        "p = q = Pool()",
        "p = Pool()\np.map(abs, xs)",
        "p = Pool()\np.close()",
        "p = Pool()\nregister(p)",
        "def submit(): return p.apply(f)\np = Pool()",
        "p = Pool()\nconsume = lambda: p.map(f, xs)",
        "p = Pool()\n__all__ = ['p']",
        "p = Pool()\nglobals()['p'].apply(f)",
        "p = Pool()\nvars()['p'].apply(f)",
        "p = Pool()\neval('p.apply(f)')",
        "p = Pool()\ndef publish():\n    global __all__\n    __all__ = ['p']\npublish()",
        "p = Pool(worker=2)",
        "p = Pool(2, processes=2)",
        "p = Pool()\np = other",
        "p = other\np = Pool()",
        "p = Pool()\ndel p",
        "p = Pool()\ndef replace():\n    global p\n    p = other",
        "p = Pool(initializer=setup)",
        "p = Pool(2, setup)",
        "p = Pool(*args)",
        "p = Pool(processes=workers, **options)",
    ] {
        let body = body.replace('\n', "\n    ");
        let source =
            format!("from multiprocessing import Pool\nif __name__ == '__main__':\n    {body}");
        assert!(run(&source, UNUSED).is_empty(), "{source}");
    }
}

#[test]
fn unused_pool_needs_a_proven_constructor() {
    for body in [
        "from multiprocessing.dummy import Pool\np = Pool()",
        "from other import Pool\np = Pool()",
        "from multiprocessing import Pool as P\nP = custom\np = P()",
        "from compat import *\np = mp.Pool()",
        "def change():\n    global mp\n    mp = other\np = mp.Pool()",
        "def run[mp]():\n    p = mp.Pool()",
        "mp.Pool = other\np = mp.Pool()",
        "ctx = mp.get_context()\nctx.Pool = custom\np = ctx.Pool()",
        "setattr(mp, 'Pool', custom)\np = mp.Pool()",
        "ctx = other.get_context()\np = ctx.Pool()",
        "ctx = mp.get_context()\nctx = mp.get_context('spawn')\np = ctx.Pool()",
        "ctx = mp.get_context()\np = ctx.Pool()\nctx = other",
        "def f(): return f()\nctx = f()\np = ctx.Pool()",
        "x = x.copy()\np = x.Pool()",
    ] {
        let body = body.replace('\n', "\n    ");
        let source =
            format!("import multiprocessing as mp\nif __name__ == '__main__':\n    {body}");
        assert!(run(&source, UNUSED).is_empty(), "{source}");
    }
}

#[test]
fn main_guard_covers_only_the_startup_branch() {
    warns(
        include_str!("../fixtures/curated/samples/multiprocessing/unmanaged_pool.py"),
        "Pool(processes=workers)",
    );
    warns(
        r#"import multiprocessing as mp
if "__main__" == __name__:
    if enabled:
        p = mp.Pool(n)
        p.map(abs, xs)
else:
    other = mp.Pool()
    other.apply(f)
"#,
        "mp.Pool(n)",
    );
    for prefix in [
        "if __name__ != '__main__':",
        "if __name__ == '__main__': pass\nelse:",
        "if name == '__main__':",
        "if __name__ == 'main':",
        "__name__ = '__main__'\nif __name__ == '__main__':",
        "__all__ = ['p']\nif __name__ == '__main__':",
        "class Workers:",
        "def run():\n    global p",
    ] {
        quiet(&format!(
            "from multiprocessing import Pool\n{prefix}\n    p = Pool()\n    p.apply(f)"
        ));
    }
    quiet("import multiprocessing as mp\np = mp.Pool()\np.map(f, xs)");
}

#[test]
fn independent_work_and_repeated_operations_report_once_per_constructor() {
    warns(
        "from multiprocessing import Pool as Workers

def run(n, values):
    p: object = Workers(n)
    prepare(values)
    p.map(clean, values)
    p.apply(f)
    return p.starmap(g, values)",
        "Workers(n)",
    );
    warns(
        "from multiprocessing import get_context as context
ctx = context('spawn')
def run(context):
    p = ctx.Pool(2)
    p.map(abs, xs)",
        "ctx.Pool(2)",
    );
    warns(
        "import multiprocessing as mp
def run():
    p = mp.get_context().Pool()
    return p.apply(f)",
        "mp.get_context().Pool()",
    );
}

#[test]
fn lazy_and_asynchronous_work_kept_in_the_owner() {
    for operation in [
        "p.map_async(f, xs)",
        "task = p.apply_async(f)\n    return task.get()",
        "return p.starmap_async(f, xs).get()",
        "return list(p.imap(f, xs))",
        "return [item for item in p.imap(f, xs)]",
        "from builtins import list as collect\n    return collect(p.imap(f, xs))",
        "items = p.imap_unordered(f, xs)\n    for item in items: print(item)",
        "for item in p.imap(f, xs): print(item)",
    ] {
        warns(
            &format!(
                "import multiprocessing as mp\ndef run():\n    ctx = mp.get_context()\n    p = ctx.Pool()\n    {operation}"
            ),
            "ctx.Pool()",
        );
    }
}

#[test]
fn explicit_cleanup_unused_and_escaping_pools() {
    for body in [
        "p = Pool()",
        "p = Pool()\n    return p",
        "with Pool() as p: p.map(f, xs)",
        "p = Pool()\n    with p: p.map(f, xs)",
        "p = Pool()\n    try: p.map(f, xs)\n    finally: p.close(); p.join()",
        "p = Pool()\n    p.apply_async(f)\n    p.terminate()",
        "p = Pool()\n    p.map(f, xs)\n    return p",
        "p = Pool()\n    p.map(f, xs)\n    register(p)",
        "p = Pool()\n    p.map(f, xs)\n    self.pool = p",
        "p = Pool()\n    p.map(f, xs)\n    alias = p",
        "p = Pool()\n    p.map(f, xs)\n    atexit.register(p.close)",
        "p = Pool()\n    p.map(f, xs)\n    return lambda: p.apply(g)",
        "p = Pool()\n    p.map(f, xs)\n    p = other",
        "self.p = Pool()\n    self.p.map(f, xs)",
        "p = q = Pool()\n    p.map(f, xs)",
        "p = Pool()\n    callback(p.map)",
    ] {
        quiet(&format!(
            "from multiprocessing import Pool\ndef run():\n    {body}"
        ));
    }
}

#[test]
fn do_not_recommend_terminating_work_that_escapes() {
    for body in [
        "return p.imap(f, xs)",
        "return iter(p.imap(f, xs))",
        "yield p.imap_unordered(f, xs)",
        "return p.apply_async(f)",
        "self.items = p.imap(f, xs)",
        "items = p.imap(f, xs)\n    return items",
        "task = p.map_async(f, xs)\n    pass_on(task)",
        "items = p.imap(f, xs)\n    return lambda: list(items)",
        "return (x for x in p.imap(f, xs))",
        "return [p.imap(f, xs) for xs in batches]",
        "from builtins import list as collect\n    collect = passthrough\n    return collect(p.imap(f, xs))",
        "return list(p.imap(f, xs))\n    list = passthrough",
    ] {
        quiet(&format!(
            "from multiprocessing import Pool\ndef run():\n    p = Pool()\n    p.apply(g)\n    {body}"
        ));
    }
}

#[test]
fn require_proven_process_pool_and_context_origins() {
    quiet(
        "from multiprocessing import Pool\ndef run():\n    p = Pool()\n    p.apply(f)\n    from multiprocessing.dummy import Pool",
    );
    for prefix in [
        "from multiprocessing.dummy import Pool\ndef run():",
        "import multiprocessing\nfrom other import Pool\ndef run():",
        "from multiprocessing import Pool\ndef run(Pool):",
        "from multiprocessing import Pool\ndef run[Pool]():",
        "from multiprocessing import Pool\nfrom compat import *\ndef run():",
        "from multiprocessing import Pool\nPool = custom\ndef run():",
        "from multiprocessing import Pool\ndef change():\n    global Pool\n    Pool = custom\ndef run():",
    ] {
        quiet(&format!("{prefix}\n    p = Pool()\n    p.map(f, xs)"));
    }
    for prefix in [
        "def run(ctx):",
        "def run():\n    ctx = other.get_context()",
        "def run():\n    ctx = mp.get_context()\n    ctx = alternate",
        "def run():\n    ctx = mp.get_context()\n    ctx = mp.get_context()",
        "def run[mp]():\n    ctx = mp.get_context()",
        "ctx = mp.get_context()\ndef run[ctx]():",
        "def f(): return f()\ndef run():\n    ctx = f()",
        "def run():\n    ctx = ctx.copy()",
    ] {
        quiet(&format!(
            "import multiprocessing as mp\n{prefix}\n    p = ctx.Pool()\n    p.map(f, xs)"
        ));
    }
}

#[test]
fn main_guard_flags_unguarded_module_constructions() {
    warns_rule(
        MAIN_GUARD,
        include_str!("../fixtures/curated/samples/multiprocessing/pool_without_main_guard.py"),
        "mp.Pool(2)",
        MAIN_GUARD_MSG,
    );
    for (source, ctor) in [
        (
            "import multiprocessing\np = multiprocessing.Pool(2)",
            "multiprocessing.Pool(2)",
        ),
        (
            "from multiprocessing import Pool as Workers\np: object = Workers(2)",
            "Workers(2)",
        ),
        (
            "from multiprocessing import Pool\na = b = Pool(2)",
            "Pool(2)",
        ),
        (
            "from multiprocessing import get_context as gc\nctx = gc('spawn')\nctx.Pool(2)",
            "ctx.Pool(2)",
        ),
    ] {
        warns_rule(MAIN_GUARD, source, ctor, MAIN_GUARD_MSG);
    }
    for (body, ctor) in [
        ("mp.Pool(2)", "mp.Pool(2)"),
        ("res = mp.Pool(2).map(abs, [-1, 2])", "mp.Pool(2)"),
        (
            "with timer(), mp.Pool(2) as p:\n    p.map(abs, [-1, 2])",
            "mp.Pool(2)",
        ),
        (
            "try:\n    mp.Pool(2)\nfinally:\n    done = True",
            "mp.Pool(2)",
        ),
        ("xs = (x for x in mp.Pool(1).map(abs, [-1]))", "mp.Pool(1)"),
        ("run = lambda p=mp.Pool(1): p", "mp.Pool(1)"),
        ("def run(p=mp.Pool(1)):\n    return p", "mp.Pool(1)"),
        (
            "for x in mp.Pool(1).map(abs, [-1]):\n    pass",
            "mp.Pool(1)",
        ),
        ("mp.get_context().Pool(2)", "mp.get_context().Pool(2)"),
        (
            "mp.get_context('spawn').Pool(2)",
            "mp.get_context('spawn').Pool(2)",
        ),
        (
            "mp.get_context(method='forkserver').Pool(2)",
            "mp.get_context(method='forkserver').Pool(2)",
        ),
        (
            "mp.get_context(None).Pool(2)",
            "mp.get_context(None).Pool(2)",
        ),
        (
            "mp.set_start_method('spawn', force=True)\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "mp.set_start_method('fork', force=True)\nmp.get_context('spawn').Pool(1)",
            "mp.get_context('spawn').Pool(1)",
        ),
        (
            "if __name__ == '__main__':\n    mp.set_start_method('fork')\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "if __name__ == '__main__':\n    pass\nelse:\n    mp.get_context('spawn').Pool(1)",
            "mp.get_context('spawn').Pool(1)",
        ),
        (
            "if '__main__' == __name__:\n    pass\nelse:\n    mp.Pool(2)",
            "mp.Pool(2)",
        ),
        ("if __name__ != '__main__':\n    mp.Pool(2)", "mp.Pool(2)"),
        (
            "if not (__name__ == '__main__'):\n    mp.Pool(2)",
            "mp.Pool(2)",
        ),
        (
            "import multiprocessing.dummy\nmp.Pool(1)\nmp.Pool = multiprocessing.dummy.Pool\nmp.Pool(2)",
            "mp.Pool(1)",
        ),
        (
            "import multiprocessing.dummy\nif __name__ == '__main__':\n    mp.Pool = multiprocessing.dummy.Pool\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
    ] {
        warns_rule(
            MAIN_GUARD,
            &format!("import multiprocessing as mp\n{body}"),
            ctor,
            MAIN_GUARD_MSG,
        );
    }
}

#[test]
fn main_guard_handles_early_exit_inverted_guards() {
    for body in [
        "import sys\nif __name__ != '__main__':\n    sys.exit(0)\nmp.Pool(1)",
        "from sys import exit as stop\nif '__main__' != __name__:\n    stop()\nmp.Pool(1)",
        "import os\nif __name__ != '__main__':\n    os._exit(0)\nmp.Pool(1)",
        "if __name__ != '__main__':\n    raise SystemExit(0)\nmp.Pool(1)",
        "if __name__ != '__main__':\n    return\nmp.Pool(1)",
        "if __name__ != '__main__':\n    exit()\nmp.Pool(1)",
        "if __name__ != '__main__':\n    quit()\nmp.Pool(1)",
        "import sys\nif not (__name__ == '__main__'):\n    sys.exit(0)\nmp.Pool(1)",
        "import sys\nif __name__ != '__main__':\n    print('not main')\n    sys.exit(1)\nwith mp.Pool(2) as p:\n    p.map(abs, [-1, 2])",
        "import sys\nif __name__ != '__main__':\n    if quiet:\n        sys.exit(0)\n    else:\n        raise SystemExit(1)\nmp.Pool(1)",
        "import sys\nif __name__ == '__main__':\n    setup()\nelse:\n    sys.exit(0)\nmp.Pool(1)",
    ] {
        quiet_rule(MAIN_GUARD, &format!("import multiprocessing as mp\n{body}"));
    }

    for (body, ctor) in [
        (
            "import sys\nmp.Pool(1)\nif __name__ != '__main__':\n    sys.exit(0)",
            "mp.Pool(1)",
        ),
        (
            "import sys\nif __name__ != '__main__':\n    mp.Pool(1)\n    sys.exit(0)",
            "mp.Pool(1)",
        ),
        (
            "import sys\nif __name__ == '__main__':\n    setup()\nelse:\n    mp.Pool(1)\n    sys.exit(0)",
            "mp.Pool(1)",
        ),
        (
            "import sys\nif __name__ != '__main__':\n    sys.exit(mp.Pool(1))",
            "mp.Pool(1)",
        ),
        (
            "import sys\nif __name__ != '__main__':\n    if strict:\n        sys.exit(0)\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "import sys\nif __name__ != '__main__' and strict:\n    sys.exit(0)\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "import sys\nsys = fake\nif __name__ != '__main__':\n    sys.exit(0)\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "def exit():\n    pass\nif __name__ != '__main__':\n    exit()\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "import sys\ntry:\n    if __name__ != '__main__':\n        sys.exit(0)\nexcept SystemExit:\n    pass\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "import sys\nif __name__ != '__main__':\n    try:\n        sys.exit(0)\n    except SystemExit:\n        pass\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "import sys\ntry:\n    if __name__ != '__main__':\n        sys.exit(0)\nfinally:\n    mp.Pool(1)",
            "mp.Pool(1)",
        ),
        (
            "import sys\ndef check():\n    if __name__ != '__main__':\n        sys.exit(0)\nmp.Pool(1)",
            "mp.Pool(1)",
        ),
    ] {
        warns_rule(
            MAIN_GUARD,
            &format!("import multiprocessing as mp\n{body}"),
            ctor,
            MAIN_GUARD_MSG,
        );
    }
}

#[test]
fn main_guard_suppresses_fork_overrides_ambiguous_guards_and_deferred_scopes() {
    for body in [
        // Fork / ambiguous start methods and context overrides
        "mp.get_context(method='fork').Pool(1)",
        "mp.get_context(*('fork',)).Pool(1)",
        "mp.get_context(**kw).Pool(1)",
        "mp.get_context(mode).Pool(1)",
        "ctx = mp.get_context('fork')\nctx.Pool(1)",
        "mp.set_start_method('fork', force=True)\nmp.Pool(1)",
        "mp.set_start_method('fork')\nmp.get_context().Pool(1)",
        "mp.set_start_method(mode)\nmp.Pool(1)",
        "import multiprocessing.dummy\nctx = mp.get_context('spawn')\nctx.Pool = multiprocessing.dummy.Pool\nctx.Pool(1)",
        "import multiprocessing.dummy\nmp.Pool = multiprocessing.dummy.Pool\nmp.Pool(1)",
        "ctx = mp.get_context('spawn')\nsetattr(ctx, 'Pool', custom)\nctx.Pool(1)",
        // Guarded, conditional, short-circuited, and deferred execution paths
        "if __name__ != '__main__':\n    pass\nelse:\n    mp.Pool(1)",
        "if not (__name__ != '__main__'):\n    mp.Pool(1)",
        "if flag:\n    pass\nelif __name__ == '__main__':\n    mp.Pool(1)",
        "if enabled:\n    mp.Pool(1)",
        "if __name__ == '__main__' and enabled:\n    mp.Pool(1)",
        "if __name__ == '__main__' or debug:\n    mp.Pool(1)",
        "if __name__ == '__main__':\n    pass\nelif fallback:\n    pass\nelse:\n    mp.Pool(1)",
        "for n in ((1,) if __name__ == '__main__' else ()):\n    mp.Pool(n)",
        "x = __name__ == '__main__' != mp.Pool(1)",
        "p = mp.Pool(1) if __name__ == '__main__' else None",
        "p = __name__ == '__main__' and mp.Pool(1)",
        "match __name__:\n    case '__main__':\n        mp.Pool(1)",
        "while cond:\n    mp.Pool(1)",
        "try:\n    assert __name__ == '__main__'\nexcept AssertionError:\n    pass\nelse:\n    mp.Pool(1)",
        "try:\n    pass\nexcept ImportError:\n    mp.Pool(1)",
        "async def main():\n    mp.Pool(1)",
        "make = lambda: mp.Pool(1)",
        "pools = (mp.Pool(1) for _ in range(2))",
        "class Workers:\n    pool = mp.Pool(1)",
        "p: mp.Pool(1) = None",
        // Shadowed __name__, rebound contexts, and non-recursive self-references
        "__name__ = '__main__'\nmp.Pool(1)",
        "__name__ = '__main__'\nif __name__ == '__main__':\n    mp.Pool(1)",
        "ctx = other.get_context()\nctx.Pool(1)",
        "ctx = mp.get_context('spawn')\nctx = other\nctx.Pool(1)",
        "ctx = mp.get_context('spawn')\nctx = mp.get_context('spawn')\nctx.Pool(1)",
        "def f():\n    return f()\nctx = f()\nctx.Pool(1)",
        "ctx = ctx.copy()\nctx.Pool(1)",
    ] {
        quiet_rule(MAIN_GUARD, &format!("import multiprocessing as mp\n{body}"));
    }
    for source in [
        "from multiprocessing import set_start_method as ssm, Pool\nssm('fork', force=True)\nPool(1)",
        "from multiprocessing.dummy import Pool\nPool(2)",
        "import multiprocessing.dummy as mp\nmp.Pool(2)",
        "import multiprocessing\nfrom other import Pool\nPool(2)",
        "from multiprocessing import Pool\nfrom compat import *\nPool(2)",
        "from multiprocessing import Pool\nPool = custom\nPool(2)",
        "from multiprocessing import Pool\nPool(2)\nPool = custom",
        "from multiprocessing import Pool\ndef change():\n    global Pool\n    Pool = custom\nPool(2)",
        "from multiprocessing import Pool\nitems = [Pool() for Pool in factories]",
        "from multiprocessing import Pool\nclass C[Pool]:\n    p = Pool()",
        "from multiprocessing import Pool\ndef f[Pool]():\n    return Pool()",
    ] {
        quiet_rule(MAIN_GUARD, source);
    }
}

#[test]
fn all_three_multiprocessing_rules_remain_disjoint() {
    let unguarded = "import multiprocessing as mp\np = mp.Pool(2)\np.map(abs, [-1, 2])\n";
    let res = run(unguarded, "multiprocessing");
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].rule.id, MAIN_GUARD);

    let unguarded_unused = "import multiprocessing as mp\np = mp.Pool(2)\n";
    let res = run(unguarded_unused, "multiprocessing");
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].rule.id, MAIN_GUARD);

    let guarded = "import multiprocessing as mp\nif __name__ == '__main__':\n    idle = mp.Pool(2)\n    busy = mp.Pool(4)\n    busy.map(abs, [-1, 2])\n";
    let res = run(guarded, "multiprocessing");
    let ids: Vec<_> = res.iter().map(|d| d.rule.id).collect();
    assert_eq!(ids, [UNUSED, UNMANAGED]);
}

#[test]
fn main_guard_handles_many_repeated_pool_calls_linearly() {
    let mut source = String::from(
        "import multiprocessing as mp\n# mention set_start_method to exercise cache\n",
    );
    for _ in 0..1000 {
        source.push_str("mp.Pool(1)\n");
    }
    let diagnostics = run(&source, MAIN_GUARD);
    assert_eq!(diagnostics.len(), 1000);
}

#[test]
fn unmanaged_pool_respects_member_overrides() {
    for source in [
        "import multiprocessing as mp\nimport multiprocessing.dummy\nmp.Pool = multiprocessing.dummy.Pool\ndef run():\n    p = mp.Pool(2)\n    return p.map(str, [1, 2])\n",
        "import multiprocessing as mp\nimport multiprocessing.dummy\nctx = mp.get_context('spawn')\nctx.Pool = multiprocessing.dummy.Pool\ndef run():\n    p = ctx.Pool(2)\n    return p.map(str, [1, 2])\n",
    ] {
        quiet(source);
    }
}
