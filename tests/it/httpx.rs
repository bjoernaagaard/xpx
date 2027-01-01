use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, Pack, RuleSet, Severity};

const RULE_ID: &str = "httpx/ignored-transport-options";

fn run(source: &str) -> Vec<Diagnostic> {
    run_rule(source, RULE_ID)
}

fn run_rule(source: &str, rule: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).expect("valid selector");
    let result = xpx::check_source(source, Path::new("client.py"), &rules);
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

#[track_caller]
fn assert_hits(source: &str, expected: &[(&str, &str, &str)]) -> Vec<Diagnostic> {
    let diags = run(source);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    let expected_pairs: Vec<(&str, String)> = expected
        .iter()
        .map(|(span, client, kw)| {
            let detail = if *kw == "http2" {
                " (though `http2=True` still checks that `h2` is installed)"
            } else {
                ""
            };
            (
                *span,
                format!(
                    "`{kw}` on `httpx.{client}` does not configure the supplied transport{detail}. Configure the transport directly if it supports this option."
                ),
            )
        })
        .collect();
    let expected_refs: Vec<(&str, &str)> = expected_pairs
        .iter()
        .map(|(span, msg)| (*span, msg.as_str()))
        .collect();
    assert_eq!(actual, expected_refs, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, RULE_ID);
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
fn golden_fixture_metadata_and_pack_registration() {
    assert_eq!(Pack::Httpx.meta().import_roots, &["httpx"]);
    assert!(!Pack::Httpx.meta().every_file);
    assert!(RuleSet::from_selectors(&["httpx".to_string()], &[]).is_ok());

    let source = include_str!("../fixtures/curated/samples/httpx/ignored_transport_options.py");
    let diags = assert_hits(
        source,
        &[
            (
                "limits=httpx.Limits(max_connections=10)",
                "Client",
                "limits",
            ),
            ("verify=ssl.create_default_context()", "Client", "verify"),
            ("http2=True", "Client", "http2"),
            ("http1=False", "AsyncClient", "http1"),
            ("cert=\"client.pem\"", "AsyncClient", "cert"),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [8, 9, 10, 13, 14]);
}

#[test]
fn import_forms_source_order_and_proven_transport_origins() {
    assert_hits(
        r#"
import httpx
import httpx as hx
import httpx._client
from httpx import AsyncClient as AC, Client, MockTransport
from httpx._client import Client as RawClient
from httpx._transports.default import HTTPTransport

class RetryTransport(HTTPTransport):
    pass

class PlainTransport:
    pass

def f(flag, handler, app):
    hx.Client(transport=hx.HTTPTransport(), proxy=None, verify=False, http2=True)
    Client(transport=MockTransport(handler), limits=httpx.Limits(max_connections=5))
    AC(transport=httpx.ASGITransport(app=app), http1=False)
    RawClient(transport=httpx.WSGITransport(app=app), cert=("c.pem", "k.pem"))
    httpx._client.Client(transport=RetryTransport(), verify=True)
    Client(transport=PlainTransport(), http2=True)
    t: httpx.HTTPTransport = httpx.HTTPTransport(retries=2)
    Client(transport=t, limits=httpx.Limits(max_connections=3))
    if flag:
        branch = httpx.HTTPTransport(retries=1)
    else:
        branch = httpx.HTTPTransport(retries=2)
    Client(transport=branch, http1=False)
    Client(
        transport=httpx.HTTPTransport(retries=1) if flag else httpx.HTTPTransport(),
        http2=True,
    )
    Client(transport=(inline := httpx.HTTPTransport()), http2=True)
"#,
        &[
            ("verify=False", "Client", "verify"),
            ("http2=True", "Client", "http2"),
            ("limits=httpx.Limits(max_connections=5)", "Client", "limits"),
            ("http1=False", "AsyncClient", "http1"),
            ("cert=(\"c.pem\", \"k.pem\")", "Client", "cert"),
            ("verify=True", "Client", "verify"),
            ("http2=True", "Client", "http2"),
            ("limits=httpx.Limits(max_connections=3)", "Client", "limits"),
            ("http1=False", "Client", "http1"),
            ("http2=True", "Client", "http2"),
            ("http2=True", "Client", "http2"),
        ],
    );
}

#[test]
fn skips_unknown_or_nullable_transports_proxy_and_safe_options() {
    for source in [
        // Nullable / unknown transport sources (must NOT guess non-None)
        "import httpx\ndef f(cfg, get_transport):\n    httpx.Client(transport=cfg.get('transport'), limits=httpx.Limits(max_connections=7))\n    httpx.Client(transport=get_transport(), http2=True)\n",
        "import httpx\nt = None\nif True:\n    t = httpx.HTTPTransport()\nhttpx.Client(transport=t, http2=True)\n",
        "import httpx\nt = httpx.HTTPTransport()\ndef clear():\n    global t\n    t = None\nhttpx.Client(transport=t, http2=True)\n",
        "import httpx\ndef f(flag):\n    t = httpx.HTTPTransport() if flag else None\n    httpx.Client(transport=t, http2=True)\n",
        "import httpx\nclass Custom(httpx.HTTPTransport):\n    def __new__(cls):\n        return None\nhttpx.Client(transport=Custom(), http2=True)\n",
        "import httpx\n@wrap\nclass Custom(httpx.HTTPTransport):\n    pass\nhttpx.Client(transport=Custom(), http2=True)\n",
        "import httpx\nclass Custom(httpx.HTTPTransport, metaclass=Meta):\n    pass\nhttpx.Client(transport=Custom(), http2=True)\n",
        "import httpx\nclass Custom(UnknownBase):\n    pass\nhttpx.Client(transport=Custom(), http2=True)\n",
        // Nullable methods, attributes, and nested classes on local classes
        "import httpx\nclass Config:\n    @staticmethod\n    def get_transport() -> httpx.BaseTransport | None:\n        return None\nhttpx.Client(transport=Config.get_transport(), limits=httpx.Limits(max_connections=7))\n",
        "import httpx\nclass Config:\n    @classmethod\n    def make_transport(cls):\n        return None\nt = Config.make_transport()\nhttpx.Client(transport=t, limits=httpx.Limits(max_connections=7))\n",
        "import httpx\nclass Config:\n    options = {}\nhttpx.Client(transport=Config.options.get('transport'), limits=httpx.Limits(max_connections=7))\n",
        "import httpx\nclass Outer:\n    class Inner:\n        def __new__(cls):\n            return None\nhttpx.Client(transport=Outer.Inner(), limits=httpx.Limits(max_connections=7))\n",
        // Proxy / legacy proxies / kwargs / cert=None / non-ignored options
        "import httpx\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, proxy='http://localhost:8080', verify=False)\n",
        "import httpx\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, proxies='http://localhost:8080', verify=False)\n",
        "import httpx\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, cert=None, trust_env=False, timeout=5.0, headers={'a': 'b'}, mounts={})\n",
        "import httpx\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, http2=True, **kwargs)\n",
        // Annotations, type aliases, raises/warns contexts
        "from typing import Annotated\nimport httpx\nt = httpx.HTTPTransport()\nx: Annotated[int, httpx.Client(transport=t, http2=True)]\ntype T = Annotated[int, httpx.Client(transport=t, http2=True)]\n",
        "import httpx\nimport pytest\nt = httpx.HTTPTransport()\nwith pytest.raises(ImportError):\n    httpx.Client(transport=t, http2=True)\n",
        // Bitwise/unrelated controls from spec
        "import httpx\n_ = {1, 2} | {3}\n_ = frozenset({1}) & {1}\n_ = 0b101 & 0b011\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn respects_shadowing_rebinding_wildcards_pep695_and_class_scoping() {
    assert_hits(
        r"
import httpx
from httpx import Client

t = httpx.HTTPTransport(retries=3)

class Outer:
    httpx = None
    Client = None

    class Inner:
        client = httpx.Client(transport=t, http2=True)

class OwnClassImport:
    from httpx import Client as LocalClient

    client = LocalClient(transport=t, verify=False)

class ClassWithOtherHttpxAttr:
    httpx = object()
    client = Client(transport=t, http1=False)
",
        &[
            ("http2=True", "Client", "http2"),
            ("verify=False", "Client", "verify"),
            ("http1=False", "Client", "http1"),
        ],
    );

    for source in [
        // Wildcard import
        "import httpx\nfrom other_lib import *\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, http2=True)\n",
        // Shadowed params & global rebinding
        "import httpx\nt = httpx.HTTPTransport()\ndef shadowed(Client, httpx):\n    Client(transport=t, http2=True)\n    httpx.Client(transport=t, limits=httpx.Limits(max_connections=5))\n",
        "import httpx\nt = httpx.HTTPTransport()\nh = httpx\ndef rebind(x):\n    global h\n    h = x\nh.Client(transport=t, http2=True)\n",
        "from httpx import Client\nt = httpx.HTTPTransport()\ndef rebind(x):\n    global Client\n    Client = x\nClient(transport=t, http2=True)\n",
        // Relative imports & no import
        "from . import httpx\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, http2=True)\n",
        "from .httpx import Client, HTTPTransport\nClient(transport=HTTPTransport(), http2=True)\n",
        // Class-body later assignment, enclosing function later assignment, mangling, PEP 695
        "import httpx\nt = httpx.HTTPTransport()\nclass C:\n    c = httpx.Client(transport=t, http2=True)\n    httpx = object()\n",
        "from httpx import Client, HTTPTransport\ndef outer():\n    t = HTTPTransport()\n    class C:\n        c = Client(transport=t, http2=True)\n    Client = object\n",
        "from httpx import Client as __Client, HTTPTransport\n_C__Client = object\nclass C:\n    c = __Client(transport=HTTPTransport(), http2=True)\n",
        "import httpx\nt = httpx.HTTPTransport()\ndef f[httpx]():\n    httpx.Client(transport=t, http2=True)\n",
        "import httpx\nt = httpx.HTTPTransport()\ndef f[t]():\n    httpx.Client(transport=t, http2=True)\n",
    ] {
        assert_clean(source);
    }
}

const TIMEOUT_RULE_ID: &str = "httpx/incomplete-timeout-config";
const TIMEOUT_MISSING_MSG: &str = "`httpx.Timeout(...)` raises `ValueError` unless a default timeout (such as `5.0` or `None`) or all four of `connect`, `read`, `write`, and `pool` are provided.";
const TIMEOUT_OVERRIDE_MSG: &str = "Passing an `httpx.Timeout` instance together with phase overrides raises `AssertionError`. Construct a new `httpx.Timeout` from its individual phases instead.";

fn run_timeout(source: &str) -> Vec<Diagnostic> {
    let rules =
        RuleSet::from_selectors(&[TIMEOUT_RULE_ID.to_string()], &[]).expect("valid selector");
    let result = xpx::check_source(source, Path::new("timeout.py"), &rules);
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

#[track_caller]
fn assert_timeout_hits(source: &str, expected: &[(&str, &str)]) -> Vec<Diagnostic> {
    let diags = run_timeout(source);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, TIMEOUT_RULE_ID);
        assert_eq!(diag.severity, Severity::Error);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[track_caller]
fn assert_timeout_clean(source: &str) {
    let diags = run_timeout(source);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

#[test]
fn timeout_golden_fixture_and_exact_spans() {
    let source = include_str!("../fixtures/curated/samples/httpx/incomplete_timeout_config.py");
    let diags = assert_timeout_hits(
        source,
        &[
            ("httpx.Timeout()", TIMEOUT_MISSING_MSG),
            ("httpx.Timeout(connect=5.0)", TIMEOUT_MISSING_MSG),
            ("httpx.Timeout(connect=5.0, read=10.0)", TIMEOUT_MISSING_MSG),
            (
                "httpx.Timeout(connect=5.0, read=10.0, write=10.0)",
                TIMEOUT_MISSING_MSG,
            ),
            (
                "httpx.Timeout(httpx.Timeout(5.0), connect=10.0)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(timeout=base, read=30.0)",
                TIMEOUT_OVERRIDE_MSG,
            ),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [6, 7, 8, 9, 10, 13]);
}

#[test]
fn timeout_import_forms_unset_and_proven_instance_origins() {
    assert_timeout_hits(
        r"
import httpx
import httpx as hx
import httpx._config
from httpx import Timeout as T
from httpx._config import DEFAULT_TIMEOUT_CONFIG, UNSET, Timeout as RawTimeout, UnsetType

class AppTimeout(httpx.Timeout):
    def __init__(self, *, connect=5.0):
        super().__init__(5.0, connect=connect)

def f(flag, options, maybe_connect=UNSET):
    hx.Timeout()
    T(read=10.0)
    RawTimeout(UNSET, connect=5.0)
    httpx._config.Timeout(connect=1, read=2, write=3, pool=UnsetType())
    httpx.Timeout(DEFAULT_TIMEOUT_CONFIG, connect=10.0)
    httpx.Timeout(AppTimeout(connect=5.0), read=20.0)
    base: httpx.Timeout = httpx.Timeout(5.0)
    custom_read = 30.0
    httpx.Timeout(base, read=custom_read)
    httpx.Timeout(base, read=UnsetType())
    fresh_unset = UnsetType()
    httpx.Timeout(base, write=fresh_unset)
    httpx.Timeout(base, connect=options.get('connect', UNSET), read=5 * 60)
    httpx.Timeout(base, connect=maybe_connect, read=10.0)
    if flag:
        branch = httpx.Timeout(5.0)
    else:
        branch = httpx.Timeout(10.0)
    httpx.Timeout(branch, pool=1.0)
    httpx.Timeout(httpx.Timeout(5.0) if flag else httpx.Timeout(10.0), write=2.0)
    httpx.Timeout((inline := httpx.Timeout(5.0)), connect=None)
",
        &[
            ("hx.Timeout()", TIMEOUT_MISSING_MSG),
            ("T(read=10.0)", TIMEOUT_MISSING_MSG),
            ("RawTimeout(UNSET, connect=5.0)", TIMEOUT_MISSING_MSG),
            (
                "httpx._config.Timeout(connect=1, read=2, write=3, pool=UnsetType())",
                TIMEOUT_MISSING_MSG,
            ),
            (
                "httpx.Timeout(DEFAULT_TIMEOUT_CONFIG, connect=10.0)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(AppTimeout(connect=5.0), read=20.0)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(base, read=custom_read)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(base, read=UnsetType())",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(base, write=fresh_unset)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(base, connect=options.get('connect', UNSET), read=5 * 60)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout(base, connect=maybe_connect, read=10.0)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            ("httpx.Timeout(branch, pool=1.0)", TIMEOUT_OVERRIDE_MSG),
            (
                "httpx.Timeout(httpx.Timeout(5.0) if flag else httpx.Timeout(10.0), write=2.0)",
                TIMEOUT_OVERRIDE_MSG,
            ),
            (
                "httpx.Timeout((inline := httpx.Timeout(5.0)), connect=None)",
                TIMEOUT_OVERRIDE_MSG,
            ),
        ],
    );
}

#[test]
fn timeout_skips_valid_variadic_type_error_unset_and_unproven_forms() {
    for source in [
        // Valid Timeout forms, singleton UNSET copy, and UnsetType() with all four phases
        "import httpx\nfrom httpx._config import UNSET, UnsetType\nbase = httpx.Timeout(5.0)\nhttpx.Timeout(5.0)\nhttpx.Timeout(None)\nhttpx.Timeout(None, connect=5.0)\nhttpx.Timeout(timeout=5.0, read=30.0)\nhttpx.Timeout(connect=5.0, read=10.0, write=10.0, pool=5.0)\nhttpx.Timeout(UNSET, connect=1.0, read=2.0, write=3.0, pool=4.0)\nhttpx.Timeout(UnsetType(), connect=1.0, read=2.0, write=3.0, pool=4.0)\nhttpx.Timeout(base)\nhttpx.Timeout(base, connect=UNSET)\nhttpx.Timeout(base, read=UNSET)\n",
        "import httpx\nfrom httpx._config import UNSET\nbase = httpx.Timeout(5.0)\noptions = {}\nhttpx.Timeout(base, read=options.get('read', UNSET))\n",
        "import httpx\ndef make(custom_read):\n    base = httpx.Timeout(5.0)\n    return httpx.Timeout(base, read=custom_read)\n",
        "import httpx\nfrom httpx._config import UNSET\ndef make(connect=UNSET):\n    base = httpx.Timeout(5.0)\n    return httpx.Timeout(base, connect=connect)\n",
        "import httpx\nfrom httpx._config import UNSET\ndef make(flag):\n    val = UNSET if flag else 5.0\n    return httpx.Timeout(httpx.Timeout(5.0), connect=val)\n",
        // Variadic, short tuple (owned by ty), and TypeError signatures
        "import httpx\ndef f(args, kw):\n    httpx.Timeout(*args)\n    httpx.Timeout(**kw)\n    httpx.Timeout(connect=5.0, **kw)\n    httpx.Timeout(httpx.Timeout(5.0), connect=10.0, **kw)\n    httpx.Timeout((5.0,))\n    httpx.Timeout(5.0, 10.0)\n    httpx.Timeout(5.0, timeout=10.0)\n    httpx.Timeout(unknown=5.0)\n",
        // Unproven / conditional / globally rebound timeout variables
        "import httpx\ndef f(default):\n    return httpx.Timeout(default, connect=5.0)\n",
        "import httpx\ndef f(flag):\n    base = httpx.Timeout(5.0) if flag else 5.0\n    return httpx.Timeout(base, connect=5.0)\n",
        "import httpx\nbase = httpx.Timeout(5.0)\ndef clear():\n    global base\n    base = 5.0\nhttpx.Timeout(base, connect=5.0)\n",
        // Subclasses and non-Timeout classes
        "import httpx\nclass CustomTimeout:\n    def __init__(self, *, connect=None): pass\nCustomTimeout(connect=5.0)\nhttpx.Timeout(CustomTimeout(), connect=5.0)\n",
        "import httpx\nclass AppTimeout(httpx.Timeout):\n    def __init__(self, *, connect=5.0):\n        super().__init__(5.0, connect=connect)\nAppTimeout(connect=10.0)\n",
        "import httpx\nclass Weird(httpx.Timeout):\n    def __new__(cls):\n        return 5.0\nhttpx.Timeout(Weird(), connect=5.0)\n",
        "import httpx\n@wrap\nclass Dec(httpx.Timeout):\n    pass\nhttpx.Timeout(Dec(5.0), connect=5.0)\n",
        "import httpx\nclass MetaTimeout(httpx.Timeout, metaclass=Meta):\n    pass\nhttpx.Timeout(MetaTimeout(5.0), connect=5.0)\n",
        // Annotations, type aliases, raises contexts
        "from typing import Annotated\nimport httpx\nx: Annotated[int, httpx.Timeout()]\ntype T = Annotated[int, httpx.Timeout(connect=5.0)]\n",
        "import httpx\nimport pytest\nwith pytest.raises(ValueError):\n    httpx.Timeout(pool=60.0)\nwith pytest.raises(AssertionError):\n    httpx.Timeout(httpx.Timeout(5.0), connect=10.0)\n",
    ] {
        assert_timeout_clean(source);
    }
}

#[test]
fn timeout_respects_shadowing_rebinding_wildcards_pep695_and_class_scoping() {
    assert_timeout_hits(
        r"
import httpx

class Outer:
    httpx = None
    Timeout = None

    class Inner:
        t = httpx.Timeout()

class OwnClassImport:
    from httpx import Timeout as LocalTimeout

    t = LocalTimeout(connect=5.0)
",
        &[
            ("httpx.Timeout()", TIMEOUT_MISSING_MSG),
            ("LocalTimeout(connect=5.0)", TIMEOUT_MISSING_MSG),
        ],
    );

    for source in [
        "import httpx\nfrom other_lib import *\nhttpx.Timeout()\n",
        "import httpx\ndef shadowed(Timeout, httpx):\n    Timeout(connect=5.0)\n    httpx.Timeout()\n",
        "from httpx import Timeout\ndef rebind(x):\n    global Timeout\n    Timeout = x\nTimeout()\n",
        "from . import httpx\nhttpx.Timeout()\n",
        "from .httpx import Timeout\nTimeout(connect=5.0)\n",
        "import httpx\nclass C:\n    t = httpx.Timeout()\n    httpx = object()\n",
        "import httpx\nbase = 5.0\nclass C:\n    t = httpx.Timeout(base, connect=5.0)\n    base = httpx.Timeout(5.0)\n",
        "from httpx import Timeout as __Timeout\n_C__Timeout = object\nclass C:\n    t = __Timeout()\n",
        "import httpx\ndef f[httpx]():\n    httpx.Timeout()\n",
        "import httpx\nbase = httpx.Timeout(5.0)\ndef f[base]():\n    httpx.Timeout(base, connect=5.0)\n",
    ] {
        assert_timeout_clean(source);
    }
}

const FRESH: &str = "This creates a separate HTTPX connection pool on each iteration. If requests can share cookies, connections, and settings, move the client context outside the loop.";
const BYPASS: &str = "This call bypasses the enclosing HTTPX client inside the loop. If requests can share cookies, connections, and settings, use that client's matching request method instead.";

#[track_caller]
fn assert_pooling(source: &str, expected: &[(&str, &str)]) {
    let diagnostics = run_rule(source, "httpx/client-in-loop");
    let actual: Vec<_> = diagnostics
        .iter()
        .map(|d| {
            assert_eq!(d.rule.id, "httpx/client-in-loop");
            assert_eq!(d.severity, Severity::Info);
            assert_eq!(d.rule.fix_safety, FixSafety::None);
            assert!(d.fix.is_none(), "sharing cookies is not an automatic edit");
            (&source[d.range], d.message.as_str())
        })
        .collect();
    assert_eq!(actual, expected, "{source}");
}

#[test]
fn pooling_exact_spans_aliases_and_managed_clients() {
    assert_pooling(
        include_str!("../fixtures/curated/samples/httpx/client_in_loop.py"),
        &[
            ("httpx.Client(timeout=5.0)", FRESH),
            ("AC()", FRESH),
            (
                r#"httpx.get(url, params={"page": page}, timeout=5.0)"#,
                BYPASS,
            ),
        ],
    );
    assert_pooling(
        r"
import httpx as hx
from httpx import Client as C, post as send

def pages(base, paths):
    while paths:
        with C(base_url=base, timeout=None) as session:
            response = session.request('GET', paths.pop())
            session.head('/health')
    for path in paths:
        with hx.Client(base_url='https://example.org') as other:
            other.get(path).raise_for_status()

with C(timeout=3) as client:
    while rows:
        result = send(url=endpoint, json=rows.pop(), headers=headers)
        hx.request('GET', endpoint, follow_redirects=True).raise_for_status()
        hx.request(method='PUT', url=endpoint, content=payload)
",
        &[
            ("C(base_url=base, timeout=None)", FRESH),
            ("hx.Client(base_url='https://example.org')", FRESH),
            (
                "send(url=endpoint, json=rows.pop(), headers=headers)",
                BYPASS,
            ),
            ("hx.request('GET', endpoint, follow_redirects=True)", BYPASS),
            (
                "hx.request(method='PUT', url=endpoint, content=payload)",
                BYPASS,
            ),
        ],
    );
}

#[test]
fn pooling_requires_direct_unescaped_requests_on_the_unique_binding() {
    for body in [
        "pass",
        "c.close()",
        "c.stream('GET', u)",
        "c.get(u); register(c)",
        "c.get(u); alias = c",
        "c.get(u); send = c.post",
        "c.get(u); del c",
        "c.get(u); c.headers.update(extra)",
        "c.get(u); c.get = fake",
        "c.get(u); c = another",
        "c.get(u); later = lambda: c.get(u)",
        "def later(): return c.get(u)",
        "c.get(u)\n    print(c)",
        "c.get(u)\nprint(c)",
        "type T = c.get(u)",
        "x: c.get(u)",
        "try: c.get(u)\n        except Error: continue",
        "with pytest.raises(Error): c.get(u)",
    ] {
        assert_pooling(
            &format!(
                "import httpx\nfor u in urls:\n    with httpx.Client() as c:\n        {body}\n"
            ),
            &[],
        );
    }
    assert_pooling(
        r"
import httpx
async def upload(urls):
    for u in urls:
        async with httpx.AsyncClient() as a:
            await a.get(u)
            a.post(u)
        with httpx.AsyncClient() as b:
            await b.get(u)
        with httpx.Client() as c:
            c.get(u)
    with httpx.Client() as d:
        for u in urls:
            httpx.get(u)
",
        &[],
    );
}

#[test]
fn pooling_requires_compatible_constructor_and_request_options() {
    for options in [
        "base_url=u",
        "base_url=choose(u)",
        "timeout=u",
        "timeout=timeout",
        "timeout=True",
        "proxy=u",
        "auth=user",
        "cookies=jar",
        "headers=headers",
        "transport=transport",
        "mounts=mounts",
        "limits=limits",
        "verify=True",
        "cert=cert",
        "event_hooks=hooks",
        "trust_env=False",
        "*args",
        "**opts",
    ] {
        assert_pooling(
            &format!(
                "import httpx\nfor u in urls:\n    with httpx.Client({options}) as c: c.get(u)\n"
            ),
            &[],
        );
    }
    for options in [
        "base_url='https://example.org'",
        "timeout=None",
        "headers=h",
        "auth=a",
        "**opts",
    ] {
        assert_pooling(
            &format!(
                "import httpx\nwith httpx.Client({options}) as c:\n    for u in urls: httpx.get(u)\n"
            ),
            &[],
        );
    }
    assert_pooling(
        r"
import httpx
with httpx.Client() as c:
    for u in urls:
        httpx.get(u, trust_env=False)
        httpx.get(u, proxy=p)
        httpx.get(u, verify=False)
        httpx.post(u, auth=a)
        httpx.post(u, cookies=jar)
        httpx.get(u, **opts)
        httpx.get(*args)
        httpx.get(u, json=bad)
        httpx.request(u)
        httpx.get(u, unknown=True)
        httpx.stream('GET', u)
        c.get(u)
",
        &[],
    );
}

#[test]
fn pooling_rejects_modified_outer_clients_and_non_httpx_origins() {
    for mutation in [
        "c.close()",
        "c.headers['x'] = 'y'",
        "c = replacement",
        "del c",
        "register(c)",
        "c.get = fake",
    ] {
        assert_pooling(
            &format!(
                "import httpx\nwith httpx.Client() as c:\n    {mutation}\n    for u in urls: httpx.get(u)\n"
            ),
            &[],
        );
    }
    for setup in [
        "from other import *",
        "httpx.Client = Mock",
        "setattr(httpx, 'Client', Mock)",
        "def reset():\n    global httpx\n    httpx = other",
    ] {
        assert_pooling(
            &format!(
                "import httpx\n{setup}\nfor u in urls:\n    with httpx.Client() as c: c.get(u)\n"
            ),
            &[],
        );
    }
    assert_pooling(
        r"
import httpx
class Sub(httpx.Client):
    def get(self, url): return url

def fetch(httpx, Client):
    for u in urls:
        with Client() as a: a.get(u)
        with httpx.Client() as b: b.get(u)
        with Sub() as c: c.get(u)
        with Fake().Client() as d: d.get(u)

httpx.get = mock
with httpx.Client() as client:
    for u in urls:
        httpx.get(u)
        other.get(u)
        {}.get(u)
",
        &[],
    );
}

#[test]
fn pooling_stays_in_direct_loop_bodies_and_live_contexts() {
    assert_pooling(
        r"
import httpx
import pytest
for u in urls:
    httpx.get(u)
    if condition:
        with httpx.Client() as conditional: conditional.get(u)
    def later():
        with httpx.Client() as deferred: deferred.get(u)
    try:
        with httpx.Client() as retry: retry.get(u)
    except httpx.ConnectError:
        continue
    with httpx.Client() as multi, other(): multi.get(u)
    with httpx.Client() as obj.c: obj.c.get(u)
else:
    with httpx.Client() as once: once.get(url)

with pytest.raises(httpx.HTTPError):
    for u in urls:
        with httpx.Client() as expected: expected.get(u)

with httpx.Client() as c:
    def later_again():
        for u in urls: httpx.get(u)
    while httpx.get(url):
        for u in urls:
            try: httpx.get(u)
            except httpx.ConnectError: break
            x: httpx.get(u)
            type T = httpx.get(u)
            delayed = (httpx.get(v) for v in urls)
        else:
            httpx.get(url)
for u in urls: httpx.get(u)

def local_import():
    for u in urls:
        from httpx import Client
        with Client() as session: session.get(u)

def previous_iteration():
    for i, u in enumerate(urls):
        if i: register(previous)
        with httpx.Client() as previous: previous.get(u)
",
        &[],
    );
}

const MOUNT_KEY_RULE_ID: &str = "httpx/invalid-mount-key";

#[track_caller]
fn assert_mount_key_hits(source: &str, expected: &[(&str, &str)]) -> Vec<Diagnostic> {
    let diags = run_rule(source, MOUNT_KEY_RULE_ID);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    let expected_owned: Vec<(&str, String)> = expected
        .iter()
        .map(|(span, key)| {
            (
                *span,
                format!(
                    "`httpx` mount key `{key:?}` raises `ValueError` because it lacks a URL scheme prefix. Use a scheme pattern such as `\"http://\"`, `\"https://\"`, or `\"all://example.com\"`."
                ),
            )
        })
        .collect();
    let expected_refs: Vec<(&str, &str)> = expected_owned
        .iter()
        .map(|(span, msg)| (*span, msg.as_str()))
        .collect();
    assert_eq!(actual, expected_refs, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, MOUNT_KEY_RULE_ID);
        assert_eq!(diag.severity, Severity::Error);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[track_caller]
fn assert_mount_key_clean(source: &str) {
    let diags = run_rule(source, MOUNT_KEY_RULE_ID);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

#[test]
fn mount_key_golden_fixture_and_exact_spans() {
    let source = include_str!("../fixtures/curated/samples/httpx/invalid_mount_key.py");
    let diags = assert_mount_key_hits(
        source,
        &[
            ("\"http\"", "http"),
            ("\"https\"", "https"),
            ("\"all\"", "all"),
            ("\"example.com\"", "example.com"),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [6, 7, 10, 11]);
}

#[test]
fn mount_key_import_forms_source_order_and_dict_shapes() {
    assert_mount_key_hits(
        r#"
import httpx
import httpx as hx
import httpx._client
from httpx import AsyncClient as AC, Client as C
from httpx._client import AsyncClient as RawAC, Client as RawC

def f(base, extra):
    hx.Client(mounts={"http": None, "https://": None, "api.internal": httpx.HTTPTransport()})
    C(mounts={**base, "ht" "tp": httpx.HTTPTransport()}, **extra)
    AC(mounts={" ": httpx.AsyncHTTPTransport()})
    RawC(mounts={"all": None})
    RawAC(mounts={'example.com': None})
    httpx._client.Client(mounts={"ftp": None})
"#,
        &[
            ("\"http\"", "http"),
            ("\"api.internal\"", "api.internal"),
            ("\"ht\" \"tp\"", "http"),
            ("\" \"", " "),
            ("\"all\"", "all"),
            ("'example.com'", "example.com"),
            ("\"ftp\"", "ftp"),
        ],
    );
}

#[test]
fn mount_key_skips_valid_dynamic_non_literal_and_suppressed_forms() {
    for source in [
        // Valid scheme keys (including empty catch-all and explicit colon) and empty/None mounts
        "import httpx\nhttpx.Client(mounts={'': None, 'http://': None, 'https://': None, 'all://': None, 'all://example.com': None, 'http:': None, 'https://example.com:8443': None, 'socks5://': None})\nhttpx.Client(mounts={})\nhttpx.Client(mounts=None)\n",
        // Dynamic keys, unpacking, f-strings, bytes, and indirect dict variables
        "import httpx\ndef f(key, base, scheme):\n    m = {'http': None}\n    httpx.Client(mounts={key: None})\n    httpx.Client(mounts={**base})\n    httpx.Client(mounts={f'{scheme}': None})\n    httpx.Client(mounts={b'http': None})\n    httpx.Client(mounts=m)\n",
        // Positional arguments raise TypeError before URLPattern runs
        "import httpx\ndef f(args):\n    httpx.Client('pos', mounts={'http': None})\n    httpx.Client(*args, mounts={'http': None})\n",
        // Annotations, type aliases, and raises contexts
        "from typing import Annotated\nimport httpx\nx: Annotated[int, httpx.Client(mounts={'http': None})]\ntype T = Annotated[int, httpx.Client(mounts={'http': None})]\n",
        "import httpx\nimport pytest\nwith pytest.raises(ValueError):\n    httpx.Client(mounts={'http': None})\n",
        // Unrelated classes and subclasses overriding __init__
        "import httpx\nclass MyRouter:\n    def __init__(self, *, mounts=None): pass\nclass CustomClient(httpx.Client):\n    def __init__(self, *, mounts=None): super().__init__()\nMyRouter(mounts={'http': object()})\nCustomClient(mounts={'http': None})\n",
    ] {
        assert_mount_key_clean(source);
    }
}

#[test]
fn mount_key_respects_shadowing_rebinding_wildcards_pep695_and_class_scoping() {
    assert_mount_key_hits(
        r#"
import httpx

class Outer:
    httpx = None
    Client = None

    class Inner:
        client = httpx.Client(mounts={"http": None})

class OwnClassImport:
    from httpx import AsyncClient as LocalAC

    client = LocalAC(mounts={"https": None})
"#,
        &[("\"http\"", "http"), ("\"https\"", "https")],
    );

    for source in [
        "import httpx\nfrom other_lib import *\nhttpx.Client(mounts={'http': None})\n",
        "import httpx\ndef f(Client, httpx):\n    Client(mounts={'http': object()})\n    httpx.Client(mounts={'http': object()})\n",
        "from httpx import Client\ndef rebind(x):\n    global Client\n    Client = x\nClient(mounts={'http': None})\n",
        "from . import httpx\nhttpx.Client(mounts={'http': None})\n",
        "from .httpx import Client\nClient(mounts={'http': None})\n",
        "import httpx\nclass C:\n    c = httpx.Client(mounts={'http': None})\n    httpx = object()\n",
        "from httpx import Client as __Client\n_C__Client = object\nclass C:\n    c = __Client(mounts={'http': None})\n",
        "import httpx\ndef f[httpx]():\n    httpx.Client(mounts={'http': None})\n",
    ] {
        assert_mount_key_clean(source);
    }
}

const VERIFY_STR_RULE_ID: &str = "httpx/deprecated-verify-str";
const VERIFY_STR_MSG: &str = "Passing a string path to `verify=` is deprecated in httpx 0.28+ (and silently skips `cert=` in 0.29). Pass `verify=ssl.create_default_context(cafile=...)` for a file or `capath=...` for a directory.";

#[track_caller]
fn assert_verify_str_hits(source: &str, expected_spans: &[&str]) -> Vec<Diagnostic> {
    let diags = run_rule(source, VERIFY_STR_RULE_ID);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    let expected: Vec<(&str, &str)> = expected_spans
        .iter()
        .map(|span| (*span, VERIFY_STR_MSG))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, VERIFY_STR_RULE_ID);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[track_caller]
fn assert_verify_str_clean(source: &str) {
    let diags = run_rule(source, VERIFY_STR_RULE_ID);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

#[test]
fn verify_str_golden_fixture_and_exact_spans() {
    let source = include_str!("../fixtures/curated/samples/httpx/deprecated_verify_str.py");
    let diags = assert_verify_str_hits(
        source,
        &[
            "verify=\"/etc/ssl/certs/ca-certificates.crt\"",
            "verify=\"ca.pem\"",
            "verify=\"/etc/ssl/certs\"",
            "\"ca.pem\"",
            "verify=f\"{cert_dir}/ca.pem\"",
            "\"ca.pem\"",
            "verify=\"ca.pem\"",
            "verify=ca_bundle",
            "verify=str(cert_path)",
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [8, 9, 10, 11, 12, 13, 14, 17, 18]);
}

#[test]
fn verify_str_entrypoints_import_forms_and_proven_origins() {
    assert_verify_str_hits(
        r#"
import httpx
import httpx as hx
import httpx._api
import httpx._client
import httpx._config
import httpx._transports.default
from httpx import AsyncClient as AC, AsyncHTTPTransport as AHT, Client as C, create_ssl_context as mk_ssl
from httpx._api import delete, head, options, patch, post, put, request, stream
from httpx._transports.default import HTTPTransport as HT

def f(flag, path, args, kw):
    hx.Client(verify="ca" ".pem", **kw)
    AC(*args, verify=str(path))
    httpx._client.Client(verify="")
    httpx._client.AsyncClient(verify="a.pem" if flag else f"{path}/b.pem")
    HT("pos.pem")
    AHT(*args, verify="kw.pem")
    httpx._transports.default.AsyncHTTPTransport("async_pos.pem")
    mk_ssl(verify=(inline := "walrus.pem"))
    httpx._config.create_ssl_context("cfg.pem")
    request("GET", "https://example.com", verify="req.pem")
    stream("GET", "https://example.com", verify="stream.pem")
    httpx._api.get("https://example.com", verify="get.pem")
    post("https://example.com", verify="post.pem")
    put("https://example.com", verify="put.pem")
    patch("https://example.com", verify="patch.pem")
    delete("https://example.com", verify="del.pem")
    head("https://example.com", verify="head.pem")
    options("https://example.com", verify="opt.pem")
    ca_ann: str = "ann.pem"
    C(verify=ca_ann)
    if flag:
        branch = "b1.pem"
    else:
        branch = str(path)
    httpx.HTTPTransport(branch)
"#,
        &[
            "verify=\"ca\" \".pem\"",
            "verify=str(path)",
            "verify=\"\"",
            "verify=\"a.pem\" if flag else f\"{path}/b.pem\"",
            "\"pos.pem\"",
            "verify=\"kw.pem\"",
            "\"async_pos.pem\"",
            "verify=(inline := \"walrus.pem\")",
            "\"cfg.pem\"",
            "verify=\"req.pem\"",
            "verify=\"stream.pem\"",
            "verify=\"get.pem\"",
            "verify=\"post.pem\"",
            "verify=\"put.pem\"",
            "verify=\"patch.pem\"",
            "verify=\"del.pem\"",
            "verify=\"head.pem\"",
            "verify=\"opt.pem\"",
            "verify=ca_ann",
            "branch",
        ],
    );
}

#[test]
fn verify_str_skips_valid_unproven_invalid_arity_and_expected_warnings() {
    for source in [
        // Non-string verify values and positional cert= on HTTPTransport
        "import ssl, pathlib, httpx\nhttpx.Client(verify=True)\nhttpx.Client(verify=False)\nhttpx.Client(verify=None)\nhttpx.Client(verify=b'ca.pem')\nhttpx.Client(verify=pathlib.Path('ca.pem'))\nhttpx.Client(verify=ssl.create_default_context(cafile='ca.pem'))\nhttpx.HTTPTransport(True, 'cert.pem')\nhttpx.HTTPTransport(cert='cert.pem')\n",
        // Unproven / parameter / conditional non-str / globally rebound variables
        "import httpx\ndef make(verify='ca.pem', flag=False, other=None):\n    httpx.Client(verify=verify)\n    mixed = 'ca.pem' if flag else True\n    httpx.Client(verify=mixed)\n    httpx.Client(verify=other)\n",
        "import httpx\nca = 'ca.pem'\ndef clear():\n    global ca\n    ca = True\nhttpx.Client(verify=ca)\n",
        "import httpx\nca = 'ca.pem'\ndel ca\nhttpx.Client(verify=ca)\n",
        // Starred positional arg 0 and guaranteed TypeError signatures
        "import httpx\nfrom httpx import Client\ndef f(args):\n    httpx.HTTPTransport(*args)\n    httpx.HTTPTransport(*args, 'cert.pem')\n    httpx.HTTPTransport('a.pem', verify='b.pem')\n    httpx.create_ssl_context(True, verify='b.pem')\n    httpx.Client('pos', verify='ca.pem')\n    Client('ca.pem')\n    httpx.get('a', 'b', verify='ca.pem')\n    httpx.request('GET', 'a', 'b', verify='ca.pem')\n",
        // Annotations, type aliases, and expected warning/error contexts
        "from typing import Annotated\nimport httpx\nx: Annotated[int, httpx.Client(verify='ca.pem')]\ntype T = Annotated[int, httpx.Client(verify='ca.pem')]\n",
        "import httpx, pytest\nwith pytest.warns(DeprecationWarning):\n    httpx.Client(verify='ca.pem')\nwith pytest.deprecated_call():\n    httpx.HTTPTransport('ca.pem')\nwith pytest.raises(FileNotFoundError):\n    httpx.create_ssl_context('missing.pem')\n",
        // Unrelated classes, subclasses, and client instance methods
        "import httpx\nclass SubClient(httpx.Client):\n    def __init__(self, *, verify=True): super().__init__()\nclass Fake:\n    def Client(self, *, verify=True): pass\nSubClient(verify='ca.pem')\nFake().Client(verify='ca.pem')\n",
    ] {
        assert_verify_str_clean(source);
    }
}

#[test]
fn verify_str_respects_shadowing_rebinding_wildcards_pep695_and_class_scoping() {
    assert_verify_str_hits(
        r#"
import httpx

class Outer:
    httpx = None
    str = lambda x: False

    class Inner:
        client = httpx.Client(verify="ca.pem")

    def method(self, p):
        return httpx.Client(verify=str(p))

class OwnClassImport:
    from httpx import HTTPTransport as LocalTransport

    transport = LocalTransport("local.pem")
"#,
        &["verify=\"ca.pem\"", "verify=str(p)", "\"local.pem\""],
    );

    for source in [
        "import httpx\nfrom other_lib import *\nhttpx.Client(verify='ca.pem')\n",
        "import httpx\ndef f(Client, httpx, str):\n    Client(verify='ca.pem')\n    httpx.get('https://example.com', verify='ca.pem')\n    httpx.Client(verify=str('ca.pem'))\n",
        "from httpx import Client\ndef rebind(x):\n    global Client\n    Client = x\nClient(verify='ca.pem')\n",
        "import httpx\ndef rebind_str(x):\n    global str\n    str = x\nhttpx.Client(verify=str('ca.pem'))\n",
        "import httpx\nclass C:\n    str = lambda x: False\n    c = httpx.Client(verify=str('ca.pem'))\n",
        "import httpx\nclass C:\n    str = lambda x: False\n    ca = str('ca.pem')\n    c = httpx.Client(verify=ca)\n",
        "from . import httpx\nhttpx.Client(verify='ca.pem')\n",
        "from .httpx import Client\nClient(verify='ca.pem')\n",
        "import httpx\nclass C:\n    c = httpx.Client(verify='ca.pem')\n    httpx = object()\n",
        "from httpx import Client as __Client\n_C__Client = object\nclass C:\n    c = __Client(verify='ca.pem')\n",
        "import httpx\nca = 'ca.pem'\ndef f[httpx]():\n    httpx.Client(verify='ca.pem')\ndef g[ca]():\n    httpx.Client(verify=ca)\ndef h[str]():\n    httpx.Client(verify=str('ca.pem'))\n",
    ] {
        assert_verify_str_clean(source);
    }
}

#[test]
fn verify_str_builtins_aliases_and_supplied_transport_interaction() {
    // Positive: qualified builtins.str, aliased builtins module, unambiguous from-import,
    // client with explicit proxy, transport=None, unknown transport, and inner transport ctor.
    assert_verify_str_hits(
        r#"
import builtins
import builtins as bi
from builtins import str as to_str
import httpx

def f(path, maybe_transport):
    httpx.Client(verify=builtins.str("/etc/ssl/certs"))
    httpx.Client(verify=bi.str(path))
    httpx.Client(verify=to_str(path))
    httpx.Client(transport=httpx.HTTPTransport(), proxy="http://localhost:8080", verify="/missing.pem")
    httpx.AsyncClient(transport=httpx.AsyncHTTPTransport(), proxy="http://localhost:8080", verify="/missing.pem")
    httpx.Client(transport=None, verify="ca.pem")
    httpx.Client(transport=maybe_transport, verify="ca.pem")
    httpx.Client(transport=httpx.HTTPTransport(verify="inner.pem"), verify="ignored.pem")
    httpx.AsyncClient(transport=httpx.AsyncHTTPTransport("inner_async.pem"), verify="ignored.pem")
"#,
        &[
            "verify=builtins.str(\"/etc/ssl/certs\")",
            "verify=bi.str(path)",
            "verify=to_str(path)",
            "verify=\"/missing.pem\"",
            "verify=\"/missing.pem\"",
            "verify=\"ca.pem\"",
            "verify=\"ca.pem\"",
            "verify=\"inner.pem\"",
            "\"inner_async.pem\"",
        ],
    );

    assert_verify_str_hits(
        "from builtins import str\nimport httpx\nhttpx.Client(verify=str(1))\n",
        &["verify=str(1)"],
    );

    // Negative: competing/rebound builtins imports and supplied transports without proxy.
    for source in [
        "import httpx\nif True:\n    from builtins import bool as convert\nelse:\n    from builtins import str as convert\nhttpx.Client(verify=convert(1))\n",
        "import httpx\nfrom builtins import str as to_str\ndef rebind():\n    global to_str\n    to_str = bool\nhttpx.Client(verify=to_str(1))\n",
        "import httpx\ndef make():\n    return httpx.Client(verify=str(1))\nif True:\n    from builtins import bool as str\n",
        "import builtins, httpx\ndef f(builtins):\n    httpx.Client(verify=builtins.str('/etc/ssl/certs'))\n",
        "import builtins, httpx\ndef rebind(x):\n    global builtins\n    builtins = x\nhttpx.Client(verify=builtins.str('/etc/ssl/certs'))\n",
        "import httpx\nhttpx.Client(transport=httpx.HTTPTransport(), verify='/missing.pem')\nhttpx.AsyncClient(transport=httpx.AsyncHTTPTransport(), verify='/missing.pem')\nt = httpx.HTTPTransport()\nhttpx.Client(transport=t, proxy=None, verify='/missing.pem')\nat = httpx.AsyncHTTPTransport()\nhttpx.AsyncClient(transport=at, proxy=None, verify='/missing.pem')\n",
    ] {
        assert_verify_str_clean(source);
    }

    // With full httpx pack selected, supplied-transport Client reports only ignored-transport-options.
    let diags = run_rule(
        "import httpx\nhttpx.Client(transport=httpx.HTTPTransport(), verify='/missing.pem')\nhttpx.AsyncClient(transport=httpx.AsyncHTTPTransport(), verify='/missing.pem')\n",
        "httpx",
    );
    let ids: Vec<&str> = diags.iter().map(|d| d.rule.id).collect();
    assert_eq!(
        ids,
        [
            "httpx/ignored-transport-options",
            "httpx/ignored-transport-options",
        ]
    );
}
