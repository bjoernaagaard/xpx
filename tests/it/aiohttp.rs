use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, RuleSet, Severity};

fn check_rule(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).expect("valid selector");
    let result = xpx::check_source(source, Path::new("fetch.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

fn unclosed_sessions(source: &str) -> Vec<&str> {
    let rule = "aiohttp/unclosed-client-session";
    check_rule(rule, source)
        .into_iter()
        .map(|d| {
            assert_eq!(d.rule.id, rule);
            assert_eq!(d.severity, Severity::Warning);
            assert_eq!(d.rule.fix_safety, FixSafety::None);
            assert!(d.fix.is_none());
            assert!(d.message.contains("async with"));
            &source[d.range]
        })
        .collect()
}

fn sessions_in_loop(source: &str) -> Vec<Diagnostic> {
    check_rule("aiohttp/client-session-in-loop", source)
}

// ---------------------------------------------------------------------------
// aiohttp/unclosed-client-session
// ---------------------------------------------------------------------------

#[test]
fn unclosed_warns_once_per_constructor_not_per_request() {
    let source = r#"
import aiohttp as http
from aiohttp import ClientSession as Session
from aiohttp.client import ClientSession as Client

async def fetch(url, timeout):
    http.ClientSession()
    unused = Session()
    response = await http.ClientSession(timeout=timeout).get(url)
    async with Client().post(url) as other:
        await other.read()
    session: Session = Session(raise_for_status=True)
    await session.head(url)
    async with session.request("GET", url) as result:
        return await result.read()

async def stream(url):
    from aiohttp import ClientSession
    client = ClientSession()
    async with client.ws_connect(url) as ws:
        return await ws.receive()
"#;
    assert_eq!(
        unclosed_sessions(source),
        [
            "http.ClientSession()",
            "Session()",
            "http.ClientSession(timeout=timeout)",
            "Client()",
            "Session(raise_for_status=True)",
            "ClientSession()",
        ]
    );
}

#[test]
fn unclosed_skips_borrowed_connectors_and_kwargs_but_flags_inline_connectors() {
    let borrowed = r"
import aiohttp
from aiohttp import ClientSession

async def with_managed_connector(url):
    async with aiohttp.TCPConnector() as conn:
        session = aiohttp.ClientSession(connector=conn)
        async with session.get(url) as r:
            return await r.text()

async def with_try_finally_connector(url):
    conn = aiohttp.TCPConnector()
    try:
        session = aiohttp.ClientSession(connector=conn)
        async with session.get(url) as r:
            return await r.text()
    finally:
        await conn.close()

async def with_shared_param_connector(url, conn):
    session = aiohttp.ClientSession(connector=conn)
    async with session.get(url) as r:
        return await r.text()

async def with_temporary_borrowed_connector(url, conn):
    return await ClientSession(connector=conn).get(url)

async def with_factory_connector(url, make_connector):
    session = aiohttp.ClientSession(connector=make_connector())
    async with session.get(url) as r:
        return await r.text()

async def with_kwargs(url, kwargs):
    session = aiohttp.ClientSession(**kwargs)
    await session.get(url)
    await aiohttp.ClientSession(**kwargs).get(url)
";
    assert_eq!(unclosed_sessions(borrowed), [] as [&str; 0]);

    let inline = r"
import aiohttp
from aiohttp import BaseConnector, ClientSession, NamedPipeConnector, TCPConnector, UnixConnector

async def inline_connectors(url, path):
    s1 = aiohttp.ClientSession(connector=aiohttp.TCPConnector(limit=5))
    await s1.get(url)
    await ClientSession(connector=UnixConnector(path)).get(url)
    s2 = ClientSession(connector=NamedPipeConnector(path))
    await s2.get(url)
    s3 = ClientSession(connector=BaseConnector())
    await s3.get(url)
    s4 = ClientSession(connector=None)
    await s4.get(url)
    await ClientSession(connector=TCPConnector()).get(url)
";
    assert_eq!(
        unclosed_sessions(inline),
        [
            "aiohttp.ClientSession(connector=aiohttp.TCPConnector(limit=5))",
            "ClientSession(connector=UnixConnector(path))",
            "ClientSession(connector=NamedPipeConnector(path))",
            "ClientSession(connector=BaseConnector())",
            "ClientSession(connector=None)",
            "ClientSession(connector=TCPConnector())",
        ]
    );
}

#[test]
fn unclosed_skips_constructors_in_exception_and_warning_expectations() {
    let source = r"
import aiohttp
import pytest

def test_invalid_session(self):
    with pytest.raises(RuntimeError):
        aiohttp.ClientSession()
    with self.assertRaises(TypeError):
        session = aiohttp.ClientSession(connector=object())
    with pytest.warns(ResourceWarning):
        aiohttp.ClientSession().get(url)
    with other_context():
        aiohttp.ClientSession(timeout=timeout)
";
    assert_eq!(
        unclosed_sessions(source),
        ["aiohttp.ClientSession(timeout=timeout)"]
    );
}

#[test]
fn unclosed_skips_loop_carried_sessions_even_when_early_read_resolves_elsewhere() {
    let source = r"
from aiohttp import ClientSession

shared = None

async def close_later(urls):
    for i, url in enumerate(urls):
        if i:
            await client.close()
            return
        client = ClientSession()
        await client.get(url)

async def return_later(ready):
    while True:
        if ready:
            return shared
        shared = ClientSession()
        ready = True

async def store_later(groups, out):
    for i, urls in enumerate(groups):
        if i:
            out.append(session)
        for url in urls:
            session = ClientSession()
            await session.get(url)

async def annotated(urls):
    client: ClientSession
    for i, url in enumerate(urls):
        if i:
            await client.close()
            break
        client = ClientSession()
        await client.get(url)

async def condition(first):
    while first or keep(session):
        session: ClientSession = ClientSession()
        first = False
";
    assert_eq!(unclosed_sessions(source), [] as [&str; 0]);
}

#[test]
fn unclosed_still_warns_on_request_only_sessions_in_loops() {
    let source = r"
from aiohttp import ClientSession

async def fetch(urls):
    session: ClientSession
    for url in urls:
        log(url)
        session = ClientSession()
        await session.get(url)
    while more():
        client: ClientSession = ClientSession(timeout=timeout)
        async with client.post(url) as response:
            await response.read()
";
    assert_eq!(
        unclosed_sessions(source),
        ["ClientSession()", "ClientSession(timeout=timeout)"]
    );
}

#[test]
fn unclosed_session_cleanup_is_distinct_from_response_cleanup() {
    let source = r"
import aiohttp

async def fetch(url, stack):
    async with aiohttp.ClientSession() as managed:
        await managed.get(url)
    entered = aiohttp.ClientSession()
    async with entered:
        await entered.put(url)
    closed = aiohttp.ClientSession()
    try:
        await closed.delete(url)
    finally:
        await closed.close()
    await stack.enter_async_context(aiohttp.ClientSession())
    owned = aiohttp.ClientSession()
    stack.push_async_callback(owned.close)
    detached = aiohttp.ClientSession()
    await detached.patch(url)
    detached.detach()
    aiohttp.ClientSession().detach()
    await aiohttp.ClientSession().close()
";
    assert_eq!(unclosed_sessions(source), [] as [&str; 0]);
}

#[test]
fn unclosed_leaves_possible_owners_and_escaped_methods_alone() {
    let source = r"
from aiohttp import ClientSession as Session

shared = Session()

def factory():
    return Session()

async def configure(self, url, pool):
    global shared
    shared = Session()
    self.client = Session()
    self.a = local = Session()
    pool.add(Session())
    stored = Session()
    self.stored = stored
    alias = Session()
    second = alias
    external = Session()
    pool.add(external)
    bound = Session()
    pool.get(bound.get)
    pool.get(Session().get)
    captured = Session()
    async def later():
        await captured.get(url)
    deferred = Session()
    pool.add(lambda: deferred.post(url))
    returned = Session()
    await returned.get(url)
    return returned
";
    assert_eq!(unclosed_sessions(source), [] as [&str; 0]);
}

#[test]
fn unclosed_requires_one_local_binding_and_a_resolved_constructor() {
    let source = r"
import aiohttp as http
from aiohttp import ClientSession as Session
from other import ClientSession

async def fetch(url, client, http):
    await client.get(url)
    await http.ClientSession().get(url)
    await ClientSession().get(url)
    first = Session()
    first = first.copy()
    await first.get(url)
    second = Session()
    def replace():
        nonlocal second
        second = None

async def generic[Session](url):
    await Session().get(url)

async def rebound(url):
    from aiohttp import ClientSession as Client
    if use_mock:
        Client = MockClient
    await Client().get(url)

async def recursive(url):
    if url is None:
        return await recursive(url)
    client = Session()
    return await recursive(client)
";
    assert_eq!(unclosed_sessions(source), [] as [&str; 0]);
    for extra in [
        "from compat import *",
        "Session = other",
        "def swap():\n    global Session\n    Session = other",
    ] {
        let source = format!(
            "from aiohttp import ClientSession as Session\n{extra}\nasync def fetch(url):\n    await Session().get(url)\n"
        );
        assert_eq!(unclosed_sessions(&source), [] as [&str; 0], "{extra}");
    }
}

// ---------------------------------------------------------------------------
// aiohttp/client-session-in-loop
// ---------------------------------------------------------------------------

#[test]
fn loop_positive_loops_imports_and_diagnostic_contract() {
    let source = r#"import aiohttp
import aiohttp as ah
import aiohttp.client
from aiohttp import ClientSession, ClientSession as CS
from aiohttp.client import ClientSession as RawCS

async def fetch_all(urls, stream, queue):
    timeout = aiohttp.ClientTimeout(total=10)
    for url in urls:
        async with aiohttp.ClientSession() as session:
            async with session.get(url) as resp:
                await resp.read()
    async for _ in stream:
        async with ah.ClientSession(timeout=timeout):
            pass
    while queue:
        queue.pop()
        session = ClientSession(connector=None, headers={"User-Agent": "bot"})
        await session.close()
    res1 = [CS() for _ in urls]
    res2 = {RawCS() for _ in urls}
    res3 = {u: aiohttp.client.ClientSession() for u in urls}
    res4 = (aiohttp.ClientSession() for _ in urls)
    return res1, res2, res3, res4
"#;
    let diags = sessions_in_loop(source);
    assert_eq!(diags.len(), 7, "{diags:?}");
    let first = &diags[0];
    assert_eq!(first.rule.id, "aiohttp/client-session-in-loop");
    assert_eq!(first.severity, Severity::Info);
    assert!(first.fix.is_none());
    assert_eq!(
        first.message,
        "This creates a new client session inside a loop. If it runs repeatedly and the requests can share cookies and connections, create one session outside the loop and reuse it."
    );
    assert_eq!(&source[first.range], "aiohttp.ClientSession()");
}

#[test]
fn loop_skips_lazy_init_guards_and_deferred_type_aliases() {
    let negatives = r"from typing import Annotated
import aiohttp

async def lazy_local(urls):
    session = None
    try:
        for url in urls:
            if session is None:
                session = aiohttp.ClientSession()
            async with session.get(url) as resp:
                await resp.read()
    finally:
        if session is not None:
            await session.close()

async def lazy_variants(urls, skip, session=None):
    other = None
    third = None
    fourth = None
    fifth = None
    sixth = None
    for url in urls:
        if None is session:
            session = aiohttp.ClientSession()
        if not other:
            other = aiohttp.ClientSession()
        if third is None or third.closed:
            third = aiohttp.ClientSession()
        if skip and sixth is None:
            sixth = aiohttp.ClientSession()
        if skip:
            continue
        elif fourth is None:
            fourth = aiohttp.ClientSession()
        if fifth is not None:
            pass
        else:
            fifth = aiohttp.ClientSession()
        type Row = Annotated[str, aiohttp.ClientSession()]
        _ = Row

class Client:
    def __init__(self):
        self.session = None

    async def fetch_all(self, urls):
        for url in urls:
            if self.session is None:
                self.session = aiohttp.ClientSession()
            async with self.session.get(url) as resp:
                await resp.read()
";
    let diags = sessions_in_loop(negatives);
    assert!(diags.is_empty(), "{diags:?}");

    let pack_rules = RuleSet::from_selectors(&["aiohttp".to_string()], &[]).expect("valid pack");
    let lazy_only = r"import aiohttp

async def lazy_local(urls):
    session = None
    try:
        for url in urls:
            if session is None:
                session = aiohttp.ClientSession()
            async with session.get(url) as resp:
                await resp.read()
    finally:
        if session is not None:
            await session.close()
";
    let pack_result = xpx::check_source(lazy_only, Path::new("fetch.py"), &pack_rules);
    assert!(
        pack_result.diagnostics.is_empty(),
        "{:?}",
        pack_result.diagnostics
    );

    let positives = r"import aiohttp

async def reset_each_iteration(urls):
    for url in urls:
        session = None
        if session is None:
            session = aiohttp.ClientSession()
        await session.close()

async def wrong_guard(urls, other):
    session = None
    for url in urls:
        if other is None:
            session = aiohttp.ClientSession()
        if session is not None:
            await session.close()

async def inverted_guard(urls):
    session = object()
    for url in urls:
        if session is not None:
            session = aiohttp.ClientSession()
        await session.close()

async def non_lazy_or_guard(urls, force_new):
    session = None
    for url in urls:
        if force_new or session is None:
            session = aiohttp.ClientSession()
        await session.close()
";
    assert_eq!(sessions_in_loop(positives).len(), 4);
}

#[test]
fn loop_notebook_top_level_and_nested_loop_hoisting() {
    let source = r#"import aiohttp

for i in range(1, 5):
    async with aiohttp.ClientSession() as session:
        async with session.get(f"https://example.com/{i}") as resp:
            await resp.read()

async def nested(hosts, paths):
    for host in hosts:
        for _ in paths:
            async with aiohttp.ClientSession(base_url=host):
                pass
"#;
    assert_eq!(sessions_in_loop(source).len(), 2);
}

#[test]
fn loop_excludes_effectful_mutable_and_ambiguous_config() {
    let source = r#"import aiohttp

async def effectful_progress(hosts):
    while hosts:
        async with aiohttp.ClientSession(base_url=hosts.pop()):
            pass

async def mutated_headers(tokens):
    headers = {}
    for token in tokens:
        headers["Authorization"] = token
        async with aiohttp.ClientSession(headers=headers):
            pass

async def distinct_config_controls(items, cfg, proxy_auth, skip, traces, mws, opts, args):
    for item in items:
        async with aiohttp.ClientSession(proxy_auth=proxy_auth):
            pass
        async with aiohttp.ClientSession(skip_auto_headers=skip):
            pass
        async with aiohttp.ClientSession(trace_configs=traces):
            pass
        async with aiohttp.ClientSession(middlewares=mws):
            pass
        async with aiohttp.ClientSession(**opts):
            pass
        async with aiohttp.ClientSession(*args):
            pass
        async with aiohttp.ClientSession(item):
            pass
        async with aiohttp.ClientSession(base_url=cfg.base_url):
            pass
        async with aiohttp.ClientSession(headers=await item.get_headers()):
            pass
        async with aiohttp.ClientSession(headers=(h := {"X-Id": "1"})):
            pass

async def defaults_and_decorators_in_loop(items, deco):
    for item in items:
        @deco(aiohttp.ClientSession(base_url=item.url))
        def worker_attr(s=aiohttp.ClientSession(base_url=item.url)):
            return s

        @deco(aiohttp.ClientSession(base_url=item))
        def worker_name(s=aiohttp.ClientSession(base_url=item)):
            return s

        _ = lambda s=aiohttp.ClientSession(base_url=item): s

async def multi_binding_and_reassigned_config(items, queue):
    base = "https://a.example"
    base = "https://b.example"
    for _ in items:
        async with aiohttp.ClientSession(base_url=base):
            pass

    host = "https://init.example"
    for item in items:
        async with aiohttp.ClientSession(base_url=host):
            pass
        host = item

    while (next_host := queue.pop()):
        async with aiohttp.ClientSession(base_url=next_host):
            pass
"#;
    let diags = sessions_in_loop(source);
    assert!(diags.is_empty(), "{diags:?}");
}

#[test]
fn loop_excludes_non_loop_and_nested_scope_positions() {
    let source = r"import aiohttp

async def nested_defs_and_clauses(make_iter, urls):
    for url in urls:
        def sync_inner():
            return aiohttp.ClientSession()

        class Helper:
            session = aiohttp.ClientSession()

        _ = lambda: aiohttp.ClientSession()

    for _ in make_iter(aiohttp.ClientSession()):
        pass
    else:
        async with aiohttp.ClientSession():
            pass

    while False:
        pass
    else:
        async with aiohttp.ClientSession():
            pass

    return [x for x in make_iter(aiohttp.ClientSession())]
";
    assert!(sessions_in_loop(source).is_empty());
}

#[test]
fn loop_guards_shadowing_wildcards_rebinds_and_pep695_type_params() {
    let wildcard = r"from aiohttp import ClientSession
from compat import *

async def f(urls):
    for _ in urls:
        async with ClientSession():
            pass
";
    assert!(sessions_in_loop(wildcard).is_empty());

    let shadowed_and_rebound = r"import aiohttp
from aiohttp import ClientSession
from aiohttp import ClientSession as CS

def mutate():
    global CS
    CS = object

async def param_shadow(urls, ClientSession, aiohttp):
    for _ in urls:
        async with ClientSession():
            pass
        async with aiohttp.ClientSession():
            pass

async def loop_local_shadow(urls, fake):
    for _ in urls:
        async with ClientSession():
            pass
        ClientSession = fake

async def uses_rebound_alias(urls):
    for _ in urls:
        async with CS():
            pass

async def generic_shadow[ClientSession](urls):
    for _ in urls:
        async with ClientSession():
            pass

async def generic_module_shadow[aiohttp](urls):
    for _ in urls:
        async with aiohttp.ClientSession():
            pass

class ShadowedClass:
    ClientSession = object
    for _ in range(3):
        ClientSession()
";
    let diags = sessions_in_loop(shadowed_and_rebound);
    assert!(diags.is_empty(), "{diags:?}");

    let conditional_fallback = r"try:
    from aiohttp import ClientSession
except ImportError:
    from fake_http import ClientSession

async def f(urls):
    for _ in urls:
        async with ClientSession():
            pass
";
    assert!(sessions_in_loop(conditional_fallback).is_empty());

    let generic_inner_reimport = r"async def fetch[ClientSession](urls):
    from aiohttp import ClientSession
    for _ in urls:
        async with ClientSession():
            pass
";
    assert_eq!(sessions_in_loop(generic_inner_reimport).len(), 1);
}

#[test]
fn loop_handles_self_referential_patterns_without_recursion_overflow() {
    let source = r"import aiohttp

def f():
    return f()

async def cyclic(urls):
    x = {}
    for _ in urls:
        x = x.copy()
        async with aiohttp.ClientSession(headers=x):
            pass
";
    assert!(sessions_in_loop(source).is_empty());
}
