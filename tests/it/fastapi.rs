use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::{FixSafety, Pack, RuleSet, Severity};

const ON_STARTUP_MSG: &str = "FastAPI ignores `on_startup=` when `lifespan=` is also set; move startup and shutdown logic inside the `lifespan` context manager.";
const ON_SHUTDOWN_MSG: &str = "FastAPI ignores `on_shutdown=` when `lifespan=` is also set; move startup and shutdown logic inside the `lifespan` context manager.";

const LIFESPAN: &str = "fastapi/lifespan-overrides-event-handlers";
const JSON_RESPONSE: &str = "fastapi/json-response-jsonable-encoder";

fn run(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

#[track_caller]
fn assert_hits(source: &str, expected: &[(&str, &str)]) -> Vec<Diagnostic> {
    let diags = run(LIFESPAN, source);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, LIFESPAN);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[track_caller]
fn assert_clean(source: &str) {
    let diags = run(LIFESPAN, source);
    assert!(
        diags.is_empty(),
        "expected clean:\n{source}\ngot: {diags:?}"
    );
}

#[test]
fn golden_fixture_spans_metadata_and_pack_registration() {
    assert_eq!(Pack::Fastapi.meta().import_roots, &["fastapi"]);
    assert!(!Pack::Fastapi.meta().every_file);
    assert!(RuleSet::from_selectors(&["fastapi".to_string()], &[]).is_ok());

    let source =
        include_str!("../fixtures/curated/samples/fastapi/lifespan_overrides_event_handlers.py");
    let diags = assert_hits(
        source,
        &[
            ("on_startup=[init_db]", ON_STARTUP_MSG),
            ("on_shutdown=[close_db]", ON_SHUTDOWN_MSG),
            ("on_startup=[init_db]", ON_STARTUP_MSG),
            ("on_shutdown=[close_db]", ON_SHUTDOWN_MSG),
            ("on_startup=(init_db,)", ON_STARTUP_MSG),
            ("on_shutdown=[close_db]", ON_SHUTDOWN_MSG),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [22, 23, 26, 27, 29, 30]);
}

#[test]
fn source_order_mixed_empty_and_all_import_forms() {
    let diags = assert_hits(
        r"
import fastapi
import fastapi as fa
import fastapi.applications
import fastapi.applications as fa_apps
from fastapi import FastAPI as App, applications, applications as apps
from fastapi.applications import FastAPI as DirectApp

a = fastapi.FastAPI(on_shutdown=[stop], lifespan=ls, on_startup=[start])
b = fa.FastAPI(lifespan=ls, on_startup=[], on_shutdown=[stop])
c = fastapi.applications.FastAPI(lifespan=ls, on_startup=None, on_shutdown=(stop,))
d = fa_apps.FastAPI(lifespan=ls, on_startup=handlers, **extra)
e = applications.FastAPI(lifespan=ls, on_shutdown=handlers)
f = apps.FastAPI(lifespan=ls, on_startup=[start])
g = App(lifespan=get_ls(), on_startup=[start], on_shutdown=[stop])
h = DirectApp(lifespan=ls, on_startup=[start])
",
        &[
            ("on_shutdown=[stop]", ON_SHUTDOWN_MSG),
            ("on_startup=[start]", ON_STARTUP_MSG),
            ("on_shutdown=[stop]", ON_SHUTDOWN_MSG),
            ("on_shutdown=(stop,)", ON_SHUTDOWN_MSG),
            ("on_startup=handlers", ON_STARTUP_MSG),
            ("on_shutdown=handlers", ON_SHUTDOWN_MSG),
            ("on_startup=[start]", ON_STARTUP_MSG),
            ("on_startup=[start]", ON_STARTUP_MSG),
            ("on_shutdown=[stop]", ON_SHUTDOWN_MSG),
            ("on_startup=[start]", ON_STARTUP_MSG),
        ],
    );
    assert_eq!(diags[0].location.line.get(), 9);
    assert_eq!(diags[1].location.line.get(), 9);
}

#[test]
fn respects_origin_shadowing_mangling_pep695_and_class_scoping() {
    assert_hits(
        r"
from fastapi import FastAPI
from fastapi import FastAPI

class Outer:
    FastAPI = None

    class Inner:
        app = FastAPI(lifespan=ls, on_startup=[init_db])

class LocalImport:
    from fastapi import FastAPI as LocalApp
    app = LocalApp(lifespan=ls, on_shutdown=[close_db])

def factory():
    from fastapi import FastAPI as ScopedApp
    return ScopedApp(lifespan=ls, on_startup=[init_db])

def deferred_factory():
    return LateApp(lifespan=ls, on_shutdown=[close_db])

from fastapi import FastAPI as LateApp
",
        &[
            ("on_startup=[init_db]", ON_STARTUP_MSG),
            ("on_shutdown=[close_db]", ON_SHUTDOWN_MSG),
            ("on_startup=[init_db]", ON_STARTUP_MSG),
            ("on_shutdown=[close_db]", ON_SHUTDOWN_MSG),
        ],
    );

    for source in [
        // Missing fastapi import, relative imports, other library
        "app = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "from . import fastapi\napp = fastapi.FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "from .fastapi import FastAPI\napp = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "import fastapi\nfrom other import FastAPI\napp = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        // Valid FastAPI configurations, APIRouter, user types, subclass
        "from fastapi import FastAPI\napp = FastAPI(lifespan=ls)\n",
        "from fastapi import FastAPI\napp = FastAPI(on_startup=[init_db], on_shutdown=[close_db])\n",
        "from fastapi import FastAPI\napp = FastAPI(lifespan=None, on_startup=[init_db], on_shutdown=[close_db])\n",
        "from fastapi import FastAPI\napp = FastAPI(lifespan=ls, on_startup=None, on_shutdown=[])\n",
        "from fastapi import FastAPI\napp = FastAPI(lifespan=ls, on_startup=(), on_shutdown=None)\n",
        "from fastapi import APIRouter\nrouter = APIRouter(lifespan=ls, on_startup=[init_db], on_shutdown=[close_db])\n",
        "from fastapi import FastAPI\nclass CustomFastAPI(FastAPI):\n    pass\napp = CustomFastAPI(lifespan=ls, on_startup=[init_db])\n",
        // Star imports
        "from fastapi import *\napp = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "from other import *\nfrom fastapi import FastAPI\napp = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        // Local shadowing, parameter shadowing, global/nonlocal rebinding, late import
        "from fastapi import FastAPI\nFastAPI = OtherApp\napp = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "from fastapi import FastAPI\napp = FastAPI(lifespan=ls, on_startup=[init_db])\nFastAPI = OtherApp\n",
        "from fastapi import FastAPI\ndef make(FastAPI):\n    return FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "from fastapi import FastAPI\ndef make():\n    app = FastAPI(lifespan=ls, on_startup=[init_db])\n    FastAPI = OtherApp\n    return app\n",
        "from fastapi import FastAPI\ndef reset():\n    global FastAPI\n    FastAPI = OtherApp\napp = FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "def outer():\n    from fastapi import FastAPI\n    def swap():\n        nonlocal FastAPI\n        FastAPI = OtherApp\n    return FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "app = FastAPI(lifespan=ls, on_startup=[init_db])\nfrom fastapi import FastAPI\n",
        // Enclosing function later assignment, class-body later assignment, conditional class import
        "from fastapi import FastAPI\ndef outer():\n    def inner():\n        return FastAPI(lifespan=ls, on_startup=[init_db])\n    FastAPI = OtherApp\n    return inner\n",
        "from fastapi import FastAPI\ndef outer():\n    class C:\n        app = FastAPI(lifespan=ls, on_startup=[init_db])\n    FastAPI = OtherApp\n",
        "from fastapi import FastAPI\nclass C:\n    app = FastAPI(lifespan=ls, on_startup=[init_db])\n    FastAPI = OtherApp\n",
        "import fastapi\nclass C:\n    if COND:\n        from fastapi import FastAPI as App\n    app = App(lifespan=ls, on_startup=[init_db])\n",
        // Class name mangling and PEP 695 shadowing
        "from fastapi import FastAPI as __App\n_C__App = OtherApp\nclass C:\n    app = __App(lifespan=ls, on_startup=[init_db])\n",
        "from fastapi import FastAPI\ndef make[FastAPI]():\n    return FastAPI(lifespan=ls, on_startup=[init_db])\n",
        "from fastapi import FastAPI\nclass C[FastAPI]:\n    app = FastAPI(lifespan=ls, on_startup=[init_db])\n",
    ] {
        assert_clean(source);
    }
}

#[test]
fn skips_proven_none_and_nullable_conditional_lifespans() {
    for source in [
        // Proven None alias (plain and type-annotated)
        "from fastapi import FastAPI\nlegacy_lifespan = None\nlegacy = FastAPI(lifespan=legacy_lifespan, on_startup=[start], on_shutdown=[stop])\n",
        "from fastapi import FastAPI\nlegacy_lifespan: object = None\nlegacy = FastAPI(lifespan=legacy_lifespan, on_startup=[start])\n",
        // Factory supplying hooks only when lifespan is None
        "from fastapi import FastAPI\ndef make(modern):\n    return FastAPI(lifespan=life if modern else None, on_startup=[] if modern else [start], on_shutdown=[] if modern else [stop])\n",
        "from fastapi import FastAPI\ndef make(legacy):\n    return FastAPI(lifespan=None if legacy else life, on_startup=[start])\n",
        // Nullable conditional via local variable, None alias branch, or bool op
        "from fastapi import FastAPI\ndef make(modern):\n    ls = life if modern else None\n    return FastAPI(lifespan=ls, on_startup=[] if modern else [start])\n",
        "from fastapi import FastAPI\nlegacy_lifespan = None\ndef make(modern):\n    return FastAPI(lifespan=life if modern else legacy_lifespan, on_startup=[start])\n",
        "from fastapi import FastAPI\napp = FastAPI(lifespan=life or None, on_startup=[start])\n",
        // Proven immutable empty handler aliases
        "from fastapi import FastAPI\nNO_HOOKS = None\nEMPTY_HOOKS = ()\napp = FastAPI(lifespan=life, on_startup=NO_HOOKS, on_shutdown=EMPTY_HOOKS)\n",
    ] {
        assert_clean(source);
    }

    // Direct conflicts, non-nullable conditionals, reassigned/rebound lifespans, and mutable list aliases still warn.
    assert_hits(
        r"
from fastapi import FastAPI

conflict = FastAPI(lifespan=life, on_startup=[start], on_shutdown=[stop])
branch_both = FastAPI(lifespan=life if use_a else other_life, on_startup=[start])
or_fallback = FastAPI(lifespan=None or life, on_shutdown=[stop])

ls = None
ls = life
reassigned = FastAPI(lifespan=ls, on_startup=[start])

g_ls = None
def enable():
    global g_ls
    g_ls = life
rebound = FastAPI(lifespan=g_ls, on_shutdown=[stop])

hooks = []
hooks.append(start)
mutated_hooks = FastAPI(lifespan=life, on_startup=hooks)
",
        &[
            ("on_startup=[start]", ON_STARTUP_MSG),
            ("on_shutdown=[stop]", ON_SHUTDOWN_MSG),
            ("on_startup=[start]", ON_STARTUP_MSG),
            ("on_shutdown=[stop]", ON_SHUTDOWN_MSG),
            ("on_startup=[start]", ON_STARTUP_MSG),
            ("on_shutdown=[stop]", ON_SHUTDOWN_MSG),
            ("on_startup=hooks", ON_STARTUP_MSG),
        ],
    );
}

const JSON_IMPORTS: &str = "from fastapi import FastAPI, APIRouter
from fastapi.responses import JSONResponse, PlainTextResponse
from fastapi.encoders import jsonable_encoder
from fastapi.datastructures import Default
";
const WRAPPER: &str = "JSONResponse(content=jsonable_encoder(item))";

#[track_caller]
fn check_json(source: &str, spans: &[&str]) -> Vec<Diagnostic> {
    let diags = run(JSON_RESPONSE, source);
    let actual: Vec<_> = diags.iter().map(|diag| &source[diag.range]).collect();
    assert_eq!(actual, spans, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, JSON_RESPONSE);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "direct returns can change the payload");
    }
    diags
}

#[test]
fn json_response_spans_messages_and_selectors() {
    let source =
        include_str!("../fixtures/curated/samples/fastapi/json_response_jsonable_encoder.py");
    let diags = check_json(
        source,
        &[
            "JSONResponse(  # xpd: json-response-jsonable-encoder\n        content=jsonable_encoder(item)\n    )",
            "Json(jsonable_encoder(obj=[item]))",
        ],
    );
    assert!(diags[0].message.contains("bypasses `response_model`"));
    assert!(diags[1].message.contains("FastAPI serializes"));
    assert!(run(LIFESPAN, source).is_empty());
}

#[test]
fn json_response_http_verbs_and_stacked_routes() {
    for method in [
        "get",
        "post",
        "put",
        "delete",
        "patch",
        "options",
        "head",
        "trace",
        "api_route",
    ] {
        let source = format!(
            "{JSON_IMPORTS}
app: FastAPI = FastAPI(default_response_class=JSONResponse)
@app.{method}('/', response_class=Default(JSONResponse), response_model=None)
async def route(item):
    return {WRAPPER}"
        );
        let diags = check_json(&source, &[WRAPPER]);
        assert!(diags[0].message.contains("FastAPI serializes"));
    }

    let source = r"
import fastapi as fa
from fastapi import encoders as enc
import starlette.responses as resp

def register():
    router = fa.APIRouter()
    @router.get('/a', response_class=resp.JSONResponse)
    @router.post('/b', response_model=PublicItem)
    def route(item):
        from fastapi.responses import JSONResponse as J
        from fastapi.encoders import jsonable_encoder as encode
        if item:
            return resp.JSONResponse(enc.jsonable_encoder(item))
        try:
            return get_default()
        except KeyError:
            return J(content=encode(obj=default))
    return router
";
    let diags = check_json(
        source,
        &[
            "resp.JSONResponse(enc.jsonable_encoder(item))",
            "J(content=encode(obj=default))",
        ],
    );
    assert!(
        diags
            .iter()
            .all(|diag| diag.message.contains("bypasses `response_model`"))
    );
}

#[test]
fn json_response_resolves_each_name_in_its_own_scope() {
    let source = r"
from fastapi.applications import FastAPI
from fastapi.routing import APIRouter as Router
from fastapi.responses import JSONResponse
from fastapi.encoders import jsonable_encoder
app = FastAPI(default_response_class=JSONResponse)

def register(FastAPI):
    @app.get('/')
    def route(app, item):
        return JSONResponse(content=jsonable_encoder(item))

class Views:
    router = Router()
    JSONResponse = other
    @router.get('/items')
    def items(item):
        return JSONResponse(content=jsonable_encoder(item))
";
    check_json(source, &[WRAPPER, WRAPPER]);
}

#[test]
fn json_response_requires_a_proven_json_route() {
    for setup in [
        "app = FastAPI()\n@app.exception_handler(ValueError)",
        "app = FastAPI()\n@app.middleware('http')",
        "app = FastAPI()\n@app.websocket('/')",
        "app = FastAPI()",
        "app = FastAPI(**config)\n@app.get('/')",
        "app = FastAPI()\n@app.get('/', **route_options)",
        "app = APIRouter(default_response_class=PlainTextResponse)\n@app.get('/')",
        "app = FastAPI(default_response_class=Default(PlainTextResponse))\n@app.get('/')",
        "app = FastAPI()\n@app.get('/', response_class=custom)",
        "app = FastAPI()\n@app.get('/', response_class=Default(PlainTextResponse))",
        "app = FastAPI()\n@app.get('/', response_class=other.Default(JSONResponse))",
        "app = FastAPI()\n@app.get('/')\n@app.get('/text', response_class=PlainTextResponse)",
        "app = FastAPI()\nplain = FastAPI(default_response_class=PlainTextResponse)\n@app.get('/')\n@plain.get('/text')",
        "app = Other()\n@app.get('/')",
        "class Custom(FastAPI): pass\napp = Custom()\n@app.get('/')",
        "app = FastAPI()\n@holder.app.get('/')",
        "app = FastAPI()\nrouter = app\n@router.get('/')",
        "app = FastAPI()\napp = APIRouter()\n@app.get('/')",
        "from other import FastAPI\napp = FastAPI()\n@app.get('/')",
        "from fastapi import *\napp = FastAPI()\n@app.get('/')",
        "app = FastAPI()\nfrom other import JSONResponse\n@app.get('/')",
        "app = FastAPI()\nfrom other import jsonable_encoder\n@app.get('/')",
        "class CustomJSONResponse(JSONResponse): pass\napp = FastAPI()\nJSONResponse = CustomJSONResponse\n@app.get('/')",
    ] {
        check_json(
            &format!("{JSON_IMPORTS}{setup}\ndef view(item):\n    return {WRAPPER}"),
            &[],
        );
    }
    for name in ["app", "FastAPI", "JSONResponse", "jsonable_encoder"] {
        let source = format!(
            "{JSON_IMPORTS}app = FastAPI()
@app.get('/')
def view(item):
    return {WRAPPER}
def swap():
    global {name}
    {name} = other"
        );
        check_json(&source, &[]);
    }
}

#[test]
fn json_response_ignores_generator_return_values() {
    let source = format!(
        "{JSON_IMPORTS}app = FastAPI()
@app.get('/stream')
def stream(item):
    yield item
    return {WRAPPER}

@app.get('/delegate')
def delegate(item):
    if item:
        return {WRAPPER}
    yield from items

@app.get('/send')
def send(item):
    return JSONResponse(jsonable_encoder((yield item)))"
    );
    check_json(&source, &[]);
}

#[test]
fn json_response_nested_generators_do_not_hide_route_returns() {
    let source = format!(
        "{JSON_IMPORTS}app = FastAPI()
@app.get('/items')
def items(item):
    def stream():
        yield item
    class Items:
        def __iter__(self):
            yield from stream()
    lazy = lambda: (yield item)
    return {WRAPPER}"
    );
    check_json(&source, &[WRAPPER]);
}

#[test]
fn json_response_skips_nested_scopes_and_shadowed_imports() {
    let source = format!(
        "{JSON_IMPORTS}app = FastAPI()
@app.get('/nested')
def outer(item):
    def inner():
        return {WRAPPER}
    class Inner:
        def view(self):
            return {WRAPPER}
    return lambda: {WRAPPER}

@app.get('/shadow')
def shadow(item, JSONResponse):
    return {WRAPPER}

@app.get('/local')
def local(item):
    from other import jsonable_encoder
    return {WRAPPER}

@app.get('/later')
def later(item):
    return {WRAPPER}
    JSONResponse = other

@app.get('/generic')
def generic[jsonable_encoder](item):
    return {WRAPPER}

def register(app):
    @app.get('/')
    def route(item):
        return {WRAPPER}

def setup():
    router = APIRouter()
    def swap():
        nonlocal router
        router = other
    @router.get('/')
    def route(item):
        return {WRAPPER}"
    );
    check_json(&source, &[]);
}

#[test]
fn json_response_requires_two_direct_single_argument_calls() {
    for value in [
        "JSONResponse(jsonable_encoder(item), 201)",
        "JSONResponse(jsonable_encoder(item), headers=headers)",
        "JSONResponse(jsonable_encoder(item), media_type='application/json')",
        "JSONResponse(jsonable_encoder(item), background=task)",
        "JSONResponse(jsonable_encoder(item), **opts)",
        "JSONResponse(*jsonable_encoder(item))",
        "JSONResponse(**jsonable_encoder(item))",
        "JSONResponse(data=jsonable_encoder(item))",
        "JSONResponse(jsonable_encoder())",
        "JSONResponse(jsonable_encoder(item, fields))",
        "JSONResponse(jsonable_encoder(item, exclude_unset=True))",
        "JSONResponse(jsonable_encoder(obj=item, custom_encoder=encoders))",
        "JSONResponse(jsonable_encoder(item, **opts))",
        "JSONResponse(jsonable_encoder(*args))",
        "JSONResponse(jsonable_encoder(**kwargs))",
        "JSONResponse(jsonable_encoder(value=item))",
        "JSONResponse(other.jsonable_encoder(item))",
        "CustomJSONResponse(jsonable_encoder(item))",
        "other.JSONResponse(jsonable_encoder(item))",
        "JSONResponse(content=data)",
        "jsonable_encoder(item)",
    ] {
        let source = format!(
            "{JSON_IMPORTS}app = FastAPI()
class CustomJSONResponse(JSONResponse): pass
@app.get('/')
def view(item):
    data = jsonable_encoder(item)
    data['extra'] = 1
    return {value}"
        );
        check_json(&source, &[]);
    }
}
