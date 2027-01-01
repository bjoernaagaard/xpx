use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::diagnostics::Applicability;
use xpx::registry::{FixSafety, Pack, RuleSet, Severity};

const RULE_ID: &str = "dagster/asset-context-isinstance-op-context";
const ASSET_SELECTION_RULE_ID: &str = "dagster/deprecated-asset-selection-method";
const COMPUTE_KIND_RULE_ID: &str = "dagster/deprecated-compute-kind";
const ENV_RULE_ID: &str = "dagster/env-var-in-configurable-resource";
const FRESHNESS_RULE_ID: &str = "dagster/superseded-freshness-api";
const FACTORY_MESSAGE: &str = "isinstance(..., OpExecutionContext) is always False for AssetExecutionContext since Dagster 1.9; check (OpExecutionContext, AssetExecutionContext) or remove the dead branch.";
const ANNOTATION_MESSAGE: &str = "AssetExecutionContext is no longer a subclass of OpExecutionContext since Dagster 1.9, so isinstance(..., OpExecutionContext) is False for AssetExecutionContext values; check whether direct callers also pass OpExecutionContext before changing this branch, or check (OpExecutionContext, AssetExecutionContext).";
const SELECTION_KEYS_MSG: &str =
    "`AssetSelection.keys()` is deprecated; use `AssetSelection.assets()` instead.";
const SELECTION_SOURCES_MSG: &str =
    "`AssetSelection.sources()` is deprecated; use `.roots()` instead.";
const ASSET_KIND_MSG: &str = "`compute_kind` is deprecated; use `kinds={...}` instead.";
const ASSET_KIND_UNSAFE_MSG: &str = "`compute_kind` is deprecated; use `kinds={...}` instead (note: kind values must be 1–63 ASCII `[A-Za-z0-9_.-]` characters).";
const MULTI_ASSET_KIND_MSG: &str = "`compute_kind` is deprecated on `@multi_asset`; pass `kinds={...}` on each `AssetSpec` or `AssetOut` instead.";

fn run_rule(rule_id: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule_id.to_string()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(
        result.syntax_error.is_none(),
        "{source}\n{:?}",
        result.syntax_error
    );
    result.diagnostics
}

fn run(source: &str) -> Vec<Diagnostic> {
    run_rule(RULE_ID, source)
}

#[track_caller]
fn assert_hits(source: &str, expected: &[(&str, &str)]) -> Vec<Diagnostic> {
    let diags = run(source);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, RULE_ID);
        assert_eq!(diag.severity, Severity::Error);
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
fn golden_fixture_spans_metadata_and_pack_registration() {
    assert_eq!(
        Pack::Dagster.meta().import_roots,
        &[
            "dagster",
            "dagster_k8s",
            "dagster_postgres",
            "dagster_msteams"
        ]
    );
    assert!(!Pack::Dagster.meta().every_file);
    assert!(RuleSet::from_selectors(&["dagster".to_string()], &[]).is_ok());

    let source =
        include_str!("../fixtures/curated/samples/dagster/asset_context_isinstance_op_context.py");
    let diags = assert_hits(
        source,
        &[
            (
                "isinstance(context, OpExecutionContext)",
                ANNOTATION_MESSAGE,
            ),
            ("isinstance(ctx, dg.OpExecutionContext)", ANNOTATION_MESSAGE),
            ("isinstance(ctx, OpExecutionContext)", FACTORY_MESSAGE),
            ("isinstance(ctx, OpExecutionContext)", FACTORY_MESSAGE),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [16, 21, 26, 31]);
}

#[test]
fn detects_annotated_factory_async_deferred_and_builtin_forms() {
    assert_hits(
        r#"
import builtins
import dagster as dg
import dagster.components
from dagster import (
    AssetExecutionContext as AssetCtx,
    OpExecutionContext as OpCtx,
    build_asset_context as make_ctx,
)

GLOBAL_CTX = make_ctx(partition_key="2026-01-01")

async def async_asset(ctx: AssetCtx, /) -> bool:
    return builtins.isinstance(ctx, OpCtx)

def kwonly_and_closure(*, ctx: dg.AssetExecutionContext) -> bool:
    def inner() -> bool:
        return isinstance(ctx, dagster.OpExecutionContext)
    return inner()

def via_get_and_global() -> tuple[bool, bool]:
    active = dg.AssetExecutionContext.get()
    return (
        isinstance(active, dg.OpExecutionContext),
        isinstance(GLOBAL_CTX, OpCtx),
    )

def local_shadow_does_not_affect_signature(ctx: AssetCtx) -> bool:
    AssetCtx = object
    return isinstance(ctx, OpCtx)
"#,
        &[
            ("builtins.isinstance(ctx, OpCtx)", ANNOTATION_MESSAGE),
            (
                "isinstance(ctx, dagster.OpExecutionContext)",
                ANNOTATION_MESSAGE,
            ),
            ("isinstance(active, dg.OpExecutionContext)", FACTORY_MESSAGE),
            ("isinstance(GLOBAL_CTX, OpCtx)", FACTORY_MESSAGE),
            ("isinstance(ctx, OpCtx)", ANNOTATION_MESSAGE),
        ],
    );

    // Typed @asset directly invoked with build_op_context(): emits qualified annotation advice,
    // never claiming "always False" or "dead branch".
    let direct_diags = assert_hits(
        r"
import dagster as dg

@dg.asset
def check_ctx(context: dg.AssetExecutionContext) -> bool:
    return isinstance(context, dg.OpExecutionContext)

print(check_ctx(dg.build_asset_context()), check_ctx(dg.build_op_context()))
",
        &[(
            "isinstance(context, dg.OpExecutionContext)",
            ANNOTATION_MESSAGE,
        )],
    );
    assert!(!direct_diags[0].message.contains("always False"));
    assert!(!direct_diags[0].message.contains("dead branch"));

    // PEP 563 future annotations with TYPE_CHECKING and late import
    assert_hits(
        r"
from __future__ import annotations
from typing import TYPE_CHECKING
from dagster import OpExecutionContext

if TYPE_CHECKING:
    from dagster import AssetExecutionContext

def type_checking_param(context: AssetExecutionContext) -> bool:
    return isinstance(context, OpExecutionContext)
",
        &[(
            "isinstance(context, OpExecutionContext)",
            ANNOTATION_MESSAGE,
        )],
    );

    assert_hits(
        r"
from __future__ import annotations
from builtins import isinstance as inst
from dagster import OpExecutionContext, build_asset_context

def deferred_and_ann_assign(context: dg.AssetExecutionContext) -> tuple[bool, bool]:
    built: dg.AssetExecutionContext = build_asset_context()
    return (
        inst(context, OpExecutionContext),
        isinstance(built, OpExecutionContext),
    )

import dagster as dg
",
        &[
            ("inst(context, OpExecutionContext)", ANNOTATION_MESSAGE),
            ("isinstance(built, OpExecutionContext)", FACTORY_MESSAGE),
        ],
    );
}

#[test]
fn ignores_dual_subclass_shadowing_rebinding_and_lookalikes() {
    for source in [
        // Dual subclass in same module (direct, aliased module, and assignment-aliased bases)
        r"
from dagster import AssetExecutionContext, OpExecutionContext

class HybridContext(AssetExecutionContext, OpExecutionContext):
    pass

def f(context: AssetExecutionContext) -> bool:
    return isinstance(context, OpExecutionContext)
",
        r"
import dagster as dg

class HybridContext(dg.AssetExecutionContext, dg.OpExecutionContext):
    pass

def f(context: dg.AssetExecutionContext) -> bool:
    return isinstance(context, dg.OpExecutionContext)
",
        r"
import dagster as dg

Asset = dg.AssetExecutionContext

class Hybrid(Asset, dg.OpExecutionContext):
    pass

def check(ctx: dg.AssetExecutionContext) -> bool:
    return isinstance(ctx, dg.OpExecutionContext)
",
        r"
import dagster as dg

Asset = dg.AssetExecutionContext
Op = dg.OpExecutionContext

class Hybrid(Asset, Op):
    pass

def check(ctx: dg.AssetExecutionContext) -> bool:
    return isinstance(ctx, dg.OpExecutionContext)
",
        // Wildcard imports
        "from dagster import *\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\nfrom other_mod import *\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        // Shadowed isinstance builtin
        "from dagster import AssetExecutionContext, OpExecutionContext\nisinstance = lambda a, b: False\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef f(context: AssetExecutionContext, isinstance=None) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef f(context: AssetExecutionContext) -> bool:\n    res = isinstance(context, OpExecutionContext)\n    isinstance = lambda a, b: False\n    return res\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef swap():\n    global isinstance\n    isinstance = lambda a, b: False\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        // Local lookalike classes / relative imports / other pack root only
        "import dagster\nclass AssetExecutionContext: pass\nclass OpExecutionContext: pass\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "import dagster\nclass OpExecutionContext: pass\ndef f(context: dagster.AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from .dagster import AssetExecutionContext, OpExecutionContext\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "import dagster_k8s\nclass AssetExecutionContext: pass\nclass OpExecutionContext: pass\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        // Rebound context (before, after, global, nonlocal, conditional)
        "from dagster import AssetExecutionContext, OpExecutionContext, build_op_context\ndef f(context: AssetExecutionContext) -> bool:\n    context = build_op_context()\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext, build_asset_context, build_op_context\nctx = build_asset_context()\ndef swap():\n    global ctx\n    ctx = build_op_context()\ndef f() -> bool:\n    return isinstance(ctx, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext, build_op_context\ndef outer(context: AssetExecutionContext) -> bool:\n    def swap():\n        nonlocal context\n        context = build_op_context()\n    swap()\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import OpExecutionContext, build_asset_context, build_op_context\ndef f(flag: bool) -> bool:\n    if flag:\n        ctx = build_asset_context()\n    else:\n        ctx = build_op_context()\n    return isinstance(ctx, OpExecutionContext)\n",
        // Variadic params, Optional/Union/quoted-union, direct call expr, starred/kw args
        "from typing import Optional, Union\nfrom dagster import AssetExecutionContext, OpExecutionContext\ndef f(*context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\ndef g(**context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\ndef h(context: Optional[AssetExecutionContext]) -> bool:\n    return isinstance(context, OpExecutionContext)\ndef u(context: Union[AssetExecutionContext, OpExecutionContext]) -> bool:\n    return isinstance(context, OpExecutionContext)\ndef q(context: 'AssetExecutionContext | OpExecutionContext') -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext, build_asset_context\ndef f(context: AssetExecutionContext, args) -> bool:\n    return isinstance(*args) or isinstance(context, *args) or isinstance(build_asset_context(), OpExecutionContext)\n",
        // PEP 695 type parameter shadowing & class-local annotation shadowing
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef f[AssetExecutionContext](context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef f[OpExecutionContext](context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\nclass C:\n    class AssetExecutionContext: pass\n    def f(self, context: AssetExecutionContext) -> bool:\n        return isinstance(context, OpExecutionContext)\n",
        // Forward annotation without from __future__ import annotations
        "from dagster import OpExecutionContext\ndef f(context: AssetExecutionContext) -> bool:\n    return isinstance(context, OpExecutionContext)\nfrom dagster import AssetExecutionContext\n",
        // Annotated assignment without factory, enclosing shadowing, class name mangling, nested dual subclass
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef f(other) -> bool:\n    ctx: AssetExecutionContext = other\n    return isinstance(ctx, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef outer():\n    def inner(ctx: AssetExecutionContext) -> bool:\n        return isinstance(ctx, OpExecutionContext)\n    AssetExecutionContext = int\n    return inner\n",
        "from dagster import AssetExecutionContext as __ac, OpExecutionContext\n_C__ac = int\nclass C:\n    def f(self, ctx: __ac) -> bool:\n        return isinstance(ctx, OpExecutionContext)\n",
        "from dagster import AssetExecutionContext, OpExecutionContext\ndef make_hybrid():\n    class HybridContext(AssetExecutionContext, OpExecutionContext):\n        pass\n    return HybridContext\ndef f(ctx: AssetExecutionContext) -> bool:\n    return isinstance(ctx, OpExecutionContext)\n",
    ] {
        assert_clean(source);
    }
}

#[track_caller]
fn assert_compute_kind_hits(source: &str, expected: &[(&str, &str, bool)]) -> Vec<Diagnostic> {
    let diags = run_rule(COMPUTE_KIND_RULE_ID, source);
    let actual: Vec<(&str, &str, bool)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str(), d.fix.is_some()))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, COMPUTE_KIND_RULE_ID);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::Unsafe);
        if let Some(fix) = &diag.fix {
            assert_eq!(fix.applicability(), Applicability::Unsafe);
        }
    }
    diags
}

#[test]
fn deprecated_compute_kind_golden_fixture_and_fixes() {
    let source = include_str!("../fixtures/curated/samples/dagster/deprecated_compute_kind.py");
    let diags = assert_compute_kind_hits(
        source,
        &[
            (r#"compute_kind="duckdb""#, ASSET_KIND_MSG, true),
            (r#"compute_kind="scikit-learn""#, ASSET_KIND_MSG, true),
            (r#"compute_kind="python""#, MULTI_ASSET_KIND_MSG, false),
            (r#"compute_kind="C++""#, ASSET_KIND_UNSAFE_MSG, false),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [5, 10, 15, 20]);

    let (safe_out, safe_count) = apply_fixes(source, &diags, false);
    assert_eq!(safe_count, 0);
    assert_eq!(safe_out, source);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"@asset(kinds={"duckdb"})"#), "{fixed}");
    assert!(
        fixed.contains(r#"@dg.asset(kinds={"scikit-learn"})"#),
        "{fixed}"
    );
    assert_compute_kind_hits(
        &fixed,
        &[
            (r#"compute_kind="python""#, MULTI_ASSET_KIND_MSG, false),
            (r#"compute_kind="C++""#, ASSET_KIND_UNSAFE_MSG, false),
        ],
    );
}

#[test]
fn deprecated_compute_kind_fixable_forms_and_boundaries() {
    let kind_63 = "a".repeat(63);
    let source = format!(
        r#"
import dagster.components
import dagster
import dagster as dg
from dagster import asset as my_asset

@dagster.asset(compute_kind='scikit-learn')
def a() -> int: return 1

@dg.asset(compute_kind=r"a_b-c.0")
def b() -> int: return 1

@my_asset(compute_kind="\x70ython")
def c() -> int: return 1

@dagster.asset(compute_kind="duck" "db")
def d() -> int: return 1

@dagster.asset(compute_kind=("duckdb"))
def e() -> int: return 1

@dagster.asset(
    compute_kind=(
        "duck"
        "db"
    )
)
def f() -> int: return 1

@dagster.asset(compute_kind="{kind_63}")
def boundary_63() -> int: return 1

@my_asset(compute_kind="duckdb")
def generic_asset[my_asset]() -> int: return 1

wrapped = my_asset(compute_kind="polars")(lambda: 1)
"#
    );
    let diags = run_rule(COMPUTE_KIND_RULE_ID, &source);
    assert_eq!(diags.len(), 9, "{diags:?}");
    assert!(
        diags
            .iter()
            .all(|d| d.message == ASSET_KIND_MSG && d.fix.is_some())
    );

    let (fixed, count) = apply_fixes(&source, &diags, true);
    assert_eq!(count, 9);
    assert!(fixed.contains("@dagster.asset(kinds={'scikit-learn'})"));
    assert!(fixed.contains(r#"@dg.asset(kinds={r"a_b-c.0"})"#));
    assert!(fixed.contains(r#"@my_asset(kinds={"\x70ython"})"#));
    assert!(fixed.contains(r#"@dagster.asset(kinds={"duck" "db"})"#));
    assert!(fixed.contains(r#"@dagster.asset(kinds={"duckdb"})"#));
    assert!(fixed.contains(&format!(r#"@dagster.asset(kinds={{"{kind_63}"}})"#)));
    assert!(fixed.contains(r#"wrapped = my_asset(kinds={"polars"})(lambda: 1)"#));
    assert!(run_rule(COMPUTE_KIND_RULE_ID, &fixed).is_empty());
}

#[test]
fn deprecated_compute_kind_suppresses_unsafe_fixes_and_ignores_controls() {
    let kind_64 = "x".repeat(64);
    let no_fix_source = format!(
        r#"
import dagster as dg
from dagster import AssetOut, asset, multi_asset

kind_var = "duckdb"
opts = {{"group_name": "g"}}

@asset(compute_kind="foo bar")
def a1() -> int: return 1

@asset(compute_kind="")
def a2() -> int: return 1

@asset(compute_kind="a/b")
def a3() -> int: return 1

@asset(compute_kind="dbt+sql")
def a4() -> int: return 1

@asset(compute_kind="café")
def a5() -> int: return 1

@asset(compute_kind="{kind_64}")
def a6() -> int: return 1

@asset(compute_kind="x" * 64)
def a7() -> int: return 1

@asset(compute_kind=kind_var)
def a8() -> int: return 1

@asset(compute_kind=f"python")
def a9() -> int: return 1

@asset(compute_kind=b"python")
def a10() -> int: return 1

@asset(compute_kind="duckdb", kinds={{"sql"}})
def b1() -> int: return 1

@dg.asset(compute_kind="python", tags={{f"dagster/kind/k{{i}}": "" for i in range(10)}})
def b_tags() -> int: return 1

@asset(compute_kind="duckdb", **opts)
def b2() -> int: return 1

@asset(
    compute_kind=(
        # keep comment
        "duckdb"
    )
)
def b3() -> int: return 1

_s = f"{{asset(compute_kind='duckdb')}}"
_t = t"{{asset(compute_kind='duckdb')}}"

@multi_asset(outs={{"m1": AssetOut()}}, compute_kind="python")
def m1() -> int: return 1

@dg.multi_asset(outs={{"m2": AssetOut()}}, compute_kind="duckdb")
def m2() -> int: return 1
"#
    );
    let diags = run_rule(COMPUTE_KIND_RULE_ID, &no_fix_source);
    assert_eq!(diags.len(), 18, "{diags:?}");
    assert!(diags.iter().all(|d| d.fix.is_none()), "{diags:?}");
    let (fixed, count) = apply_fixes(&no_fix_source, &diags, true);
    assert_eq!(count, 0);
    assert_eq!(fixed, no_fix_source);
    assert!(
        diags[..10]
            .iter()
            .all(|d| d.message == ASSET_KIND_UNSAFE_MSG)
    );
    assert!(diags[10..16].iter().all(|d| d.message == ASSET_KIND_MSG));
    assert!(
        diags[16..]
            .iter()
            .all(|d| d.message == MULTI_ASSET_KIND_MSG)
    );

    for clean in [
        // Modern API, no-ops, and excluded Dagster APIs
        "from dagster import AssetOut, AssetSpec, asset, asset_check, graph_asset, multi_asset, multi_asset_check\n@asset(kinds={'duckdb'})\ndef a(): pass\n@multi_asset(outs={'m': AssetOut(kinds={'python'})})\ndef m(): pass\n@asset(compute_kind=None)\ndef n1(): pass\n@asset(compute_kind=(None))\ndef n2(): pass\n@asset_check(asset=a, compute_kind='sql')\ndef c1(): pass\n@multi_asset_check(specs=[], compute_kind='sql')\ndef c2(): pass\n@graph_asset(compute_kind='sql')\ndef g(): pass\ns = AssetSpec('x', compute_kind='duckdb')\n",
        // Lookalikes, proxies, relative imports, other pack roots
        "import dagster\ndef asset(compute_kind=None): return lambda f: f\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        "import dagster\nclass Proxy:\n    def __getattr__(self, n): return lambda **kw: None\nobj = Proxy()\nobj.asset(compute_kind='duckdb')\nobj.multi_asset(compute_kind='duckdb')\nflags = {'compute_kind': 'duckdb'}\n",
        "from .dagster import asset\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        "import dagster_k8s\ndef asset(compute_kind=None): return lambda f: f\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        // Wildcard imports
        "from dagster import *\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        "from dagster import asset\nfrom other_mod import *\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        // Rebinding, global/nonlocal, conditional import, class/type-param shadowing, annotations
        "from dagster import asset\n@asset(compute_kind='duckdb')\ndef f(): pass\nasset = lambda **kw: (lambda fn: fn)\n",
        "from dagster import asset\ndef swap():\n    global asset\n    asset = lambda **kw: (lambda fn: fn)\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        "from dagster import asset\ndef outer():\n    def inner():\n        return asset(compute_kind='duckdb')\n    asset = lambda **kw: None\n    return inner\n",
        "if COND:\n    from dagster import asset\nelse:\n    from other import asset\n@asset(compute_kind='duckdb')\ndef f(): pass\n",
        "from dagster import asset\nclass C:\n    @asset(compute_kind='duckdb')\n    def m(self): pass\n    asset = lambda **kw: (lambda fn: fn)\n",
        "from dagster import asset as __a\n_C__a = lambda **kw: (lambda fn: fn)\nclass C:\n    @__a(compute_kind='duckdb')\n    def m(self): pass\n",
        "from dagster import asset\ndef outer[asset]():\n    return asset(compute_kind='duckdb')\n",
        "from dagster import asset\nx: asset(compute_kind='duckdb')\ntype T = asset(compute_kind='duckdb')\n",
    ] {
        let found = run_rule(COMPUTE_KIND_RULE_ID, clean);
        assert!(found.is_empty(), "expected clean:\n{clean}\ngot: {found:?}");
    }
}

#[track_caller]
fn assert_selection_hits(source: &str, expected: &[(&str, &str, bool)]) -> Vec<Diagnostic> {
    let diags = run_rule(ASSET_SELECTION_RULE_ID, source);
    let actual: Vec<(&str, &str, bool)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str(), d.fix.is_some()))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, ASSET_SELECTION_RULE_ID);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::Safe);
        if let Some(fix) = &diag.fix {
            assert_eq!(fix.applicability(), Applicability::Safe);
        }
    }
    diags
}

#[test]
fn deprecated_asset_selection_golden_fixture_and_safe_fixes() {
    let source =
        include_str!("../fixtures/curated/samples/dagster/deprecated_asset_selection_method.py");
    let diags = assert_selection_hits(
        source,
        &[
            (
                r#"AssetSelection.keys("a/b", AssetKey(["c", "d"]))"#,
                SELECTION_KEYS_MSG,
                true,
            ),
            (
                r#"dg.AssetSelection.keys(["ns", "orders"])"#,
                SELECTION_KEYS_MSG,
                true,
            ),
            (
                "AssetSelection.all().sources()",
                SELECTION_SOURCES_MSG,
                true,
            ),
            ("combined.sources()", SELECTION_SOURCES_MSG, true),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [6, 7, 9, 12]);

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 4);
    assert!(
        fixed.contains(r#"sel1 = AssetSelection.assets("a/b", AssetKey(["c", "d"]))"#),
        "{fixed}"
    );
    assert!(
        fixed.contains(r#"sel2 = dg.AssetSelection.assets(["ns", "orders"])"#),
        "{fixed}"
    );
    assert!(
        fixed.contains("roots1 = AssetSelection.all().roots()"),
        "{fixed}"
    );
    assert!(fixed.contains("roots2 = combined.roots()"), "{fixed}");
    assert!(run_rule(ASSET_SELECTION_RULE_ID, &fixed).is_empty());
}

#[test]
fn deprecated_asset_selection_keys_sources_chains_and_fixes() {
    let source = r#"
import dagster.components
import dagster
import dagster as dg
from dagster import AssetSelection as AS

empty = AS.keys()
starred = dagster.AssetSelection.keys(*my_keys)
chained = dg.AssetSelection.keys("a").sources()
double = AS.all(include_sources=True).sources().sources()
expr = (
    (AS.groups("etl") & AS.key_prefixes("ns"))
    | (AS.tag("k", "v").upstream(depth=1) - AS.kind("sql").downstream())
).without_checks().sources()

base: AS = AS.from_string("tag:env=prod")
step = base.required_multi_asset_neighbors().sinks().roots()
nested = step.upstream_source_assets().downstream().sources()

def closure_use():
    return base.sources()

_f = f"{AS.keys('a')}"
_dbg = f"{AS.keys('a')=}"
_t = t"{AS.all().sources()}"
"#;
    let diags = run_rule(ASSET_SELECTION_RULE_ID, source);
    assert_eq!(diags.len(), 12, "{diags:?}");
    let with_fix = diags.iter().filter(|d| d.fix.is_some()).count();
    let without_fix = diags.iter().filter(|d| d.fix.is_none()).count();
    assert_eq!((with_fix, without_fix), (10, 2));

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 10);
    assert!(fixed.contains("empty = AS.assets()"), "{fixed}");
    assert!(
        fixed.contains("starred = dagster.AssetSelection.assets(*my_keys)"),
        "{fixed}"
    );
    assert!(
        fixed.contains(r#"chained = dg.AssetSelection.assets("a").roots()"#),
        "{fixed}"
    );
    assert!(
        fixed.contains("double = AS.all(include_sources=True).roots().roots()"),
        "{fixed}"
    );
    assert!(fixed.contains(").without_checks().roots()"), "{fixed}");
    assert!(
        fixed.contains("nested = step.upstream_source_assets().downstream().roots()"),
        "{fixed}"
    );
    assert!(fixed.contains("return base.roots()"), "{fixed}");
    assert!(fixed.contains(r#"_f = f"{AS.assets('a')}""#), "{fixed}");
    assert!(fixed.contains(r#"_dbg = f"{AS.keys('a')=}""#), "{fixed}");
    assert!(fixed.contains(r#"_t = t"{AS.all().sources()}""#), "{fixed}");

    let remaining = run_rule(ASSET_SELECTION_RULE_ID, &fixed);
    assert_eq!(remaining.len(), 2, "{remaining:?}");
    assert!(remaining.iter().all(|d| d.fix.is_none()));
}

#[test]
fn deprecated_asset_selection_ignores_controls_subclasses_and_shadowing() {
    for clean in [
        // Unrelated .keys() / .sources() and unproven set-algebra operands
        "import os\nimport dagster\nmy_dict = {'a': 1}\nmy_dict.keys()\nos.environ.keys()\nclass Proxy:\n    def __getattr__(self, n): return lambda *a: None\nProxy().sources()\ngraph.sources()\n({1, 2} | {3}).sources()\n(dagster.AssetSelection.all() | unknown).sources()\n(unknown | dagster.AssetSelection.all()).sources()\ndagster.AssetSelection.sources()\n",
        // Same-module subclass overriding sources or keys (direct, aliased, multi-level, nested, mixin via from_coercible)
        "from dagster import AssetSelection\nclass MySelection(AssetSelection):\n    def sources(self): return self\nMySelection.keys('a')\nMySelection().sources()\nMySelection.all().sources()\nAssetSelection.all().sources()\n",
        "import dagster as dg\nBase = dg.AssetSelection\nclass Mid(Base): pass\nclass Sub(Mid):\n    def keys(self): return self\nSub.keys('a')\ndg.AssetSelection.all().sources()\n",
        "from dagster import AssetSelection\ndef make():\n    class LocalSub(AssetSelection):\n        def sources(self): return self\n    return LocalSub\nAssetSelection.all().sources()\n",
        "from dagster import AssetSelection as AS, asset\n@asset\ndef custom(): return 1\nclass SourceMixin:\n    def sources(self): return AS.assets('custom')\nclass Custom(SourceMixin, AS):\n    def resolve_inner(self, asset_graph, allow_missing): return set()\nresult = AS.from_coercible(Custom()).sources().resolve([custom])\n",
        "from dagster import AssetSelection as AS\ndef coerce(arg):\n    return AS.from_coercible(arg).sources()\n",
        // Wildcard imports
        "from dagster import *\nAssetSelection.keys('a')\nAssetSelection.all().sources()\n",
        "from dagster import AssetSelection\nfrom other_mod import *\nAssetSelection.keys('a')\nAssetSelection.all().sources()\n",
        // Shadowing, rebinding, global/nonlocal, conditional, augassign, params, class/type-param
        "from dagster import AssetSelection\nAssetSelection = CustomSelection\nAssetSelection.keys('a')\nAssetSelection.all().sources()\n",
        "from dagster import AssetSelection\ndef swap():\n    global AssetSelection\n    AssetSelection = CustomSelection\nAssetSelection.keys('a')\n",
        "from dagster import AssetSelection\nsel = AssetSelection.all()\nsel = get_unknown()\nsel.sources()\n",
        "from dagster import AssetSelection\nsel = AssetSelection.all()\nr = sel.sources()\nsel = get_unknown()\n",
        "from dagster import AssetSelection\nsel = AssetSelection.all()\ndef swap():\n    global sel\n    sel = get_unknown()\nsel.sources()\n",
        "from dagster import AssetSelection\ndef outer():\n    sel = AssetSelection.all()\n    def swap():\n        nonlocal sel\n        sel = get_unknown()\n    swap()\n    return sel.sources()\n",
        "from dagster import AssetSelection\nsel = AssetSelection.all()\nsel |= unknown\nsel.sources()\n",
        "from dagster import AssetSelection\ndef f(sel: AssetSelection):\n    return sel.sources()\ndef g(other):\n    sel: AssetSelection = other\n    return sel.sources()\n",
        "from dagster import AssetSelection\ndef f[AssetSelection]():\n    return AssetSelection.keys('a')\n",
        "from dagster import AssetSelection\nclass C:\n    sel = AssetSelection.keys('a')\n    AssetSelection = Custom\n",
        "from dagster import AssetSelection as __as\n_C__as = Custom\nclass C:\n    sel = __as.keys('a')\n",
        "from dagster import AssetSelection\nclass C:\n    sel = AssetSelection.all()\n    def m(self):\n        return sel.sources()\n",
        // Relative import, other pack root, non-empty args / kwargs, annotations, self-cycle
        "from .dagster import AssetSelection\nAssetSelection.keys('a')\nAssetSelection.all().sources()\n",
        "import dagster_k8s\nclass AssetSelection:\n    @staticmethod\n    def keys(*a): return a\nAssetSelection.keys('a')\n",
        "from dagster import AssetSelection\nAssetSelection.keys(asset_keys=['a'])\nAssetSelection.keys(**kw)\nAssetSelection.all().sources(1)\nAssetSelection.all().sources(extra=1)\nAssetSelection.all().sources(*args)\nAssetSelection.all().sources(**kw)\n",
        "from dagster import AssetSelection\nx: AssetSelection.keys('a')\ntype T = AssetSelection.all().sources()\n",
        "from dagster import AssetSelection\nx = x.upstream()\nx.sources()\n",
    ] {
        let found = run_rule(ASSET_SELECTION_RULE_ID, clean);
        assert!(found.is_empty(), "expected clean:\n{clean}\ngot: {found:?}");
    }
}

#[test]
fn resource_environment_reads_have_exact_spans_and_no_fix() {
    let source =
        include_str!("../fixtures/curated/samples/dagster/env_var_in_configurable_resource.py");
    let diags = run_rule(ENV_RULE_ID, source);
    let spans: Vec<_> = diags.iter().map(|d| &source[d.range]).collect();
    assert_eq!(
        spans,
        [
            r#"os.environ["API_KEY"]"#,
            r#"int(os.environ["PORT"])"#,
            r#"os.environ["TEAMS_WEBHOOK_URL"]"#,
            r#"os.environ["DATA_DIR"]"#,
        ]
    );
    for diag in &diags {
        assert_eq!(diag.rule.id, ENV_RULE_ID);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none());
        let advice = if source[diag.range].starts_with("int(") {
            "`EnvVar.int(...)`"
        } else {
            "`EnvVar(...)`"
        };
        assert!(diag.message.contains(advice), "{diag:?}");
        assert!(diag.message.contains("missing variables"), "{diag:?}");
    }
}

#[test]
fn resource_environment_reads_follow_imports_and_use_the_class_definition_scope() {
    let source = r#"
import os as env
import dagster as dg
from dagster import job as pipeline, ConfigurableIOManager as IO
from dagster_msteams import MSTeamsResource as Teams

class Store(IO):
    path: str
    def handle_output(self, context, obj): pass
    def load_input(self, context): pass

class Server(dg.ConfigurableResource):
    port: int

@pipeline(resource_defs={"store": Store(path=env.environ['ROOT'])})
def load(): pass

def definitions(dg, extras):
    from dagster import Definitions as Defs
    return Defs(resources={
        **extras,
        "server": Server(port=int(env.environ['PORT'])),
        "teams": Teams(hook_url=env.environ['HOOK'], **opts),
    })
"#;
    let diags = run_rule(ENV_RULE_ID, source);
    let spans: Vec<_> = diags.iter().map(|d| &source[d.range]).collect();
    assert_eq!(
        spans,
        [
            "env.environ['ROOT']",
            "int(env.environ['PORT'])",
            "env.environ['HOOK']"
        ]
    );
}

#[test]
fn resource_environment_reads_require_direct_mappings_constructors_and_values() {
    let source = r#"
import dagster as dg
import os
from os import environ
from dagster_k8s import PipesK8sClient
from third_party import MSTeamsResource

class Api(dg.ConfigurableResource):
    key: str
    port: int = 80

class Derived(Api): pass
class Definitions: pass

resources = {"api": Api(key=os.environ['K'])}
dg.Definitions(resources=resources)
Definitions(resources={"api": Api(key=os.environ['K'])})
dg.Definitions(resource_defs={"api": Api(key=os.environ['K'])})
dg.job(resources={"api": Api(key=os.environ['K'])})
dg.materialize([], resources={
    "k8s": PipesK8sClient(namespace=os.environ['NS']),
    "teams": MSTeamsResource(hook_url=os.environ['URL']),
    "child": Derived(key=os.environ['K']),
    "factory": Api.create(key=os.environ['K']),
    "getter": Api(key=os.getenv('K')),
    "default": Api(key=os.environ.get('K', 'dev')),
    "empty": Api(key=os.environ['']),
    "computed": Api(key=os.environ[key]),
    "dynamic": Api(key=os.environ[f'{prefix}_K']),
    "bare": Api(key=environ['K']),
    "cast": Api(key=str(os.environ['K'])),
    "interpolated": Api(key=f"Bearer {os.environ['K']}"),
    "compound": Api(key=os.environ['K'] + suffix),
    "hex": Api(port=int(os.environ['PORT'], 16)),
    "base": Api(port=int(os.environ['PORT'], base=10)),
    "positional": Api(os.environ['K']),
    "kwargs": Api(**os.environ['K']),
    "wrapped": wrap(Api(key=os.environ['K'])),
    **Api(key=os.environ['K']),
})
"#;
    let found = run_rule(ENV_RULE_ID, source);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn resource_environment_reads_skip_construction_hooks_and_validators() {
    for hook in [
        "def __init__(self, key): pass",
        "def __new__(cls, key): return PlainClient(key)",
        "def model_post_init(self, context): pass",
        "@pydantic.field_validator('key')\n    @classmethod\n    def check(cls, v): return v",
        "@validate(mode='after')\n    def check(self): return self",
        "@validator('key')\n    def check(cls, v): return v",
    ] {
        let source = format!(
            r#"
import os, dagster as dg, pydantic
from pydantic import validator, model_validator as validate
class Api(dg.ConfigurableResource):
    key: str
    {hook}
dg.Definitions(resources={{"api": Api(key=os.environ['K'])}})
"#
        );
        let found = run_rule(ENV_RULE_ID, &source);
        assert!(found.is_empty(), "{source}\n{found:?}");
    }
}

#[test]
fn resource_environment_reads_skip_replaced_classes() {
    let source = r#"
import os, dagster as dg
from dagster import Definitions

class PlainClient:
    def __init__(self, base_dir): self.base_dir = base_dir

dg.ConfigurableResource = PlainClient
class Api(dg.ConfigurableResource):
    base_dir: str
setattr(dg, 'FilesystemIOManager', PlainClient)
Definitions(resources={
    "api": Api(base_dir=os.environ['K']),
    "io_manager": dg.FilesystemIOManager(base_dir=os.environ['ROOT']),
})
"#;
    let found = run_rule(ENV_RULE_ID, source);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn known_resources_only_defer_string_config_fields() {
    let source = r"
import os, dagster as dg
from dagster_msteams import MSTeamsResource as Teams
dg.Definitions(resources={
    'teams': Teams(hook_url=os.environ['URL'], http_proxy=os.environ['HTTP'],
                   https_proxy=os.environ['HTTPS'], verify=os.environ['VERIFY'],
                   timeout=int(os.environ['TIMEOUT'])),
    'other': Teams(hook_url=int(os.environ['URL']), timeout=os.environ['TIMEOUT'],
                   verify=int(os.environ['VERIFY']), base_dir=os.environ['DIR']),
    'io': dg.FilesystemIOManager(base_dir=int(os.environ['DIR']), hook_url=os.environ['URL']),
})
";
    let diags = run_rule(ENV_RULE_ID, source);
    let spans: Vec<_> = diags.iter().map(|d| &source[d.range]).collect();
    assert_eq!(
        spans,
        [
            "os.environ['URL']",
            "os.environ['HTTP']",
            "os.environ['HTTPS']"
        ]
    );
}

#[test]
fn local_resource_fields_allow_optional_scalars_and_field_metadata() {
    let source = r"
from __future__ import annotations
import os, dagster as dg, typing as t
from pydantic import Field as F
from typing_extensions import Optional as Opt
class Api(dg.ConfigurableResource):
    user: str | None = None
    key: None | str = F(description='key', title='key', examples=['a'])
    path: Opt[str] = 'test'
    port: t.Optional[int] = F(default=80, deprecated=False)
    code: int | None
    retries: None | int
    @property
    def endpoint(self): return self.path

def definitions(str, t, F):
    return dg.Definitions(resources={'api': Api(
        user=os.environ['USER'], key=os.environ['KEY'], path=os.environ['PATH'],
        port=int(os.environ['PORT']), code=int(os.environ['CODE']), retries=int(os.environ['RETRIES']),
    )})
";
    let diags = run_rule(ENV_RULE_ID, source);
    assert_eq!(diags.len(), 6, "{diags:?}");
}

#[test]
fn local_resources_skip_unproven_or_constrained_fields() {
    let source = r"
import os, dagster as dg
from enum import StrEnum
from typing import Any, Literal, Annotated, Optional
from pydantic import Field, AfterValidator
class Mode(StrEnum):
    PROD = 'prod'

class Api(dg.ConfigurableResource):
    model_config = {'extra': 'allow'}
    data: Any
    port: int
    timeout: float
    name: str
    mode: Mode
    env: Literal['prod', 'dev']
    key: str = Field(min_length=20)
    positive: int = Field(gt=0)
    validated: Annotated[str, AfterValidator(check)]
    private: Optional[str] = Field(**constraints)
    dynamic: str = Field('default')
    other: int = make_field()
    duplicate: str
    duplicate: str
    if enabled:
        conditional: str

dg.Definitions(resources={'api': Api(
    data=os.environ['D'], extra=os.environ['EXTRA'], port=os.environ['PORT'],
    timeout=int(os.environ['T']), name=int(os.environ['NAME']), mode=os.environ['M'],
    env=os.environ['ENV'], key=os.environ['KEY'], positive=int(os.environ['POS']),
    validated=os.environ['V'], private=os.environ['P'], dynamic=os.environ['D'],
    other=int(os.environ['O']), duplicate=os.environ['DUPE'], conditional=os.environ['C'],
)})
";
    let found = run_rule(ENV_RULE_ID, source);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn local_resources_skip_uncertain_bases_and_shadowed_types() {
    for declaration in [
        "class Api(Mixin, Base):\n    key: str",
        "class Api(Base, *bases):\n    key: str",
        "class Api(Base, metaclass=Meta):\n    key: str",
        "class Api(Base):\n    str = Any\n    key: str",
        "str = Any\nclass Api(Base):\n    key: str",
        "class Api(Base):\n    Optional = Other\n    key: Optional[str]",
        "class Api(Base):\n    key: Optional[str]\n    str = Any",
        "class Api(Base):\n    key: str\n    key = Field(min_length=5)",
        "class Api(Base):\n    (key): str",
    ] {
        let source = format!(
            r"
from __future__ import annotations
import os, dagster as dg
from dagster import ConfigurableResource as Base
from typing import Any, Optional
class Mixin:
    def model_post_init(self, context): pass
{declaration}
dg.Definitions(resources={{'api': Api(key=os.environ['K'])}})
"
        );
        let found = run_rule(ENV_RULE_ID, &source);
        assert!(found.is_empty(), "{source}\n{found:?}");
    }
}

#[test]
fn resource_environment_reads_reject_ambiguous_names_and_overrides() {
    for change in [
        "from other import *",
        "from os import *",
        "from dagster import *",
        "Base = PlainClient",
        "Api = PlainClient",
        "dg.Definitions = other",
        "os.environ = settings",
        "def change():\n    global Api\n    Api = PlainClient",
        "def change():\n    global os\n    os = other",
        "def change():\n    global int\n    int = other",
        "int = custom",
    ] {
        let source = format!(
            r#"
import os, dagster as dg
from dagster import ConfigurableResource as Base
class Api(Base):
    port: int
{change}
dg.Definitions(resources={{"api": Api(port=int(os.environ['PORT']))}})
"#
        );
        let found = run_rule(ENV_RULE_ID, &source);
        assert!(found.is_empty(), "{source}\n{found:?}");
    }
}

const LAST_UPDATE_FRESHNESS_MSG: &str = "`build_last_update_freshness_checks` is superseded; attach `FreshnessPolicy.time_window(...)` or `FreshnessPolicy.cron(...)` directly to your assets instead.";
const TIME_PARTITION_FRESHNESS_MSG: &str = "`build_time_partition_freshness_checks` is superseded; attach `FreshnessPolicy.time_window(...)` or `FreshnessPolicy.cron(...)` directly to your assets instead.";
const SENSOR_FRESHNESS_MSG: &str = "`build_sensor_for_freshness_checks` is superseded; use `FreshnessPolicy` on your assets instead, which requires no sensor.";
const LEGACY_POLICY_CLASS_MSG: &str = "`LegacyFreshnessPolicy` is deprecated; attach top-level `FreshnessPolicy` via `freshness_policy=` on `@asset`, `AssetOut`, or `AssetSpec` instead.";
const DEPRECATED_POLICY_CLASS_MSG: &str = "`dagster.deprecated.FreshnessPolicy` is deprecated; attach top-level `FreshnessPolicy` via `freshness_policy=` on `@asset`, `AssetOut`, or `AssetSpec` instead.";
const DIRECT_KWARG_MSG: &str = "`legacy_freshness_policy` is deprecated; pass top-level `FreshnessPolicy` via `freshness_policy=` instead.";
const SOURCE_ASSET_KWARG_MSG: &str = "`legacy_freshness_policy` is deprecated on `SourceAsset`; migrate to `AssetSpec(..., freshness_policy=...)` with top-level `FreshnessPolicy` instead.";
const LOADER_KWARG_MSG: &str = "`legacy_freshness_policy` is deprecated on asset loaders; attach top-level `FreshnessPolicy` via `freshness_policy=` on each asset definition or `AssetSpec` instead.";
const MULTI_ASSET_KWARG_MSG: &str = "`legacy_freshness_policy` is unsupported on `@multi_asset`; attach top-level `FreshnessPolicy` via `freshness_policy=` on each output's `AssetOut` or `AssetSpec` instead.";

#[track_caller]
fn assert_freshness_hits(source: &str, expected: &[(&str, &str)]) -> Vec<Diagnostic> {
    let diags = run_rule(FRESHNESS_RULE_ID, source);
    let actual: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (&source[d.range], d.message.as_str()))
        .collect();
    assert_eq!(actual, expected, "{source}\n{diags:?}");
    for diag in &diags {
        assert_eq!(diag.rule.id, FRESHNESS_RULE_ID);
        assert_eq!(diag.severity, Severity::Warning);
        assert_eq!(diag.rule.fix_safety, FixSafety::None);
        assert!(diag.fix.is_none(), "rule must be diagnostic-only");
    }
    diags
}

#[test]
fn superseded_freshness_api_golden_fixture_spans_and_messages() {
    let source = include_str!("../fixtures/curated/samples/dagster/superseded_freshness_api.py");
    let diags = assert_freshness_hits(
        source,
        &[
            (
                "build_last_update_freshness_checks(  # xpd: superseded-freshness-api\n    assets=[orders], lower_bound_delta=timedelta(hours=1)\n)",
                LAST_UPDATE_FRESHNESS_MSG,
            ),
            (
                "build_time_partition_freshness_checks(  # xpd: superseded-freshness-api\n    assets=[orders], deadline_cron=\"0 9 * * *\"\n)",
                TIME_PARTITION_FRESHNESS_MSG,
            ),
            (
                "build_sensor_for_freshness_checks(freshness_checks=checks)",
                SENSOR_FRESHNESS_MSG,
            ),
            (
                "LegacyFreshnessPolicy(maximum_lag_minutes=60)",
                LEGACY_POLICY_CLASS_MSG,
            ),
            (
                "DeprecatedFreshnessPolicy(maximum_lag_minutes=30)",
                DEPRECATED_POLICY_CLASS_MSG,
            ),
            ("legacy_freshness_policy=policy", DIRECT_KWARG_MSG),
            (
                "legacy_freshness_policy=LegacyFreshnessPolicy(maximum_lag_minutes=60)",
                DIRECT_KWARG_MSG,
            ),
            ("legacy_freshness_policy=policy", DIRECT_KWARG_MSG),
            ("legacy_freshness_policy=policy", LOADER_KWARG_MSG),
        ],
    );
    let lines: Vec<usize> = diags.iter().map(|d| d.location.line.get()).collect();
    assert_eq!(lines, [24, 27, 30, 32, 33, 36, 42, 47, 48]);
}

#[test]
fn superseded_freshness_api_covers_all_apis_aliases_and_inline_destinations() {
    assert_freshness_hits(
        r#"
import dagster.components
import dagster
import dagster as dg
import dagster.deprecated as dep
from dagster import (
    AssetOut as Out,
    LegacyFreshnessPolicy as LFP,
    SourceAsset as Src,
    asset as my_asset,
    build_last_update_freshness_checks as make_lu,
    build_sensor_for_freshness_checks as make_sensor,
    build_time_partition_freshness_checks as make_tp,
    deprecated,
    load_assets_from_current_module,
    load_assets_from_modules,
    load_assets_from_package_module,
    load_assets_from_package_name,
    multi_asset,
)

dg.other = 1
setattr(dg, "unrelated", 2)

a = make_lu(assets=[])
a2 = dagster.build_last_update_freshness_checks(assets=[])
b = dg.build_time_partition_freshness_checks(assets=[], deadline_cron="0 0 * * *")
c = make_sensor(freshness_checks=a)
p1 = LFP(maximum_lag_minutes=10)
p2 = dagster.deprecated.FreshnessPolicy(maximum_lag_minutes=20)
p3 = dep.FreshnessPolicy(maximum_lag_minutes=30)
p4 = deprecated.FreshnessPolicy(maximum_lag_minutes=40)

@my_asset(legacy_freshness_policy=p1)
def generic_asset[my_asset]() -> int:
    return 1

@multi_asset(outs={"o": Out(legacy_freshness_policy=p1)}, legacy_freshness_policy=p2)
def multi() -> int:
    return 1

s = Src("raw", legacy_freshness_policy=p1)
l1 = load_assets_from_modules([m], legacy_freshness_policy=p1)
l2 = load_assets_from_current_module(legacy_freshness_policy=p1)
l3 = load_assets_from_package_module(pkg, legacy_freshness_policy=p1)
l4 = load_assets_from_package_name("pkg", legacy_freshness_policy=p1)

# Inline constructors deduplicate to the outer keyword with destination-specific guidance.
@dg.asset(legacy_freshness_policy=dg.deprecated.FreshnessPolicy(maximum_lag_minutes=5))
def inline_dep() -> int:
    return 1

s_inline = Src("raw2", legacy_freshness_policy=LFP(maximum_lag_minutes=15))
l_inline = load_assets_from_modules([m], legacy_freshness_policy=LFP(maximum_lag_minutes=15))

@multi_asset(outs={"o": Out(legacy_freshness_policy=LFP(maximum_lag_minutes=15))}, legacy_freshness_policy=LFP(maximum_lag_minutes=15))
def multi_inline() -> int:
    return 1

# Non-dagster outer call still reports the nested LegacyFreshnessPolicy constructor.
def custom_loader(**kw):
    return kw

c_inline = custom_loader(legacy_freshness_policy=LFP(maximum_lag_minutes=25))

def shadowed_inner_ctor():
    LegacyFreshnessPolicy = lambda: p1
    @dg.asset(legacy_freshness_policy=LegacyFreshnessPolicy())
    def shadowed_inline() -> int:
        return 1
"#,
        &[
            ("make_lu(assets=[])", LAST_UPDATE_FRESHNESS_MSG),
            (
                "dagster.build_last_update_freshness_checks(assets=[])",
                LAST_UPDATE_FRESHNESS_MSG,
            ),
            (
                r#"dg.build_time_partition_freshness_checks(assets=[], deadline_cron="0 0 * * *")"#,
                TIME_PARTITION_FRESHNESS_MSG,
            ),
            ("make_sensor(freshness_checks=a)", SENSOR_FRESHNESS_MSG),
            ("LFP(maximum_lag_minutes=10)", LEGACY_POLICY_CLASS_MSG),
            (
                "dagster.deprecated.FreshnessPolicy(maximum_lag_minutes=20)",
                DEPRECATED_POLICY_CLASS_MSG,
            ),
            (
                "dep.FreshnessPolicy(maximum_lag_minutes=30)",
                DEPRECATED_POLICY_CLASS_MSG,
            ),
            (
                "deprecated.FreshnessPolicy(maximum_lag_minutes=40)",
                DEPRECATED_POLICY_CLASS_MSG,
            ),
            ("legacy_freshness_policy=p1", DIRECT_KWARG_MSG),
            ("legacy_freshness_policy=p2", MULTI_ASSET_KWARG_MSG),
            ("legacy_freshness_policy=p1", DIRECT_KWARG_MSG),
            ("legacy_freshness_policy=p1", SOURCE_ASSET_KWARG_MSG),
            ("legacy_freshness_policy=p1", LOADER_KWARG_MSG),
            ("legacy_freshness_policy=p1", LOADER_KWARG_MSG),
            ("legacy_freshness_policy=p1", LOADER_KWARG_MSG),
            ("legacy_freshness_policy=p1", LOADER_KWARG_MSG),
            (
                "legacy_freshness_policy=dg.deprecated.FreshnessPolicy(maximum_lag_minutes=5)",
                DIRECT_KWARG_MSG,
            ),
            (
                "legacy_freshness_policy=LFP(maximum_lag_minutes=15)",
                SOURCE_ASSET_KWARG_MSG,
            ),
            (
                "legacy_freshness_policy=LFP(maximum_lag_minutes=15)",
                LOADER_KWARG_MSG,
            ),
            (
                "legacy_freshness_policy=LFP(maximum_lag_minutes=15)",
                MULTI_ASSET_KWARG_MSG,
            ),
            (
                "legacy_freshness_policy=LFP(maximum_lag_minutes=15)",
                DIRECT_KWARG_MSG,
            ),
            ("LFP(maximum_lag_minutes=25)", LEGACY_POLICY_CLASS_MSG),
            (
                "legacy_freshness_policy=LegacyFreshnessPolicy()",
                DIRECT_KWARG_MSG,
            ),
        ],
    );
}

#[test]
fn superseded_freshness_api_ignores_ga_none_lookalikes_shadowing_and_mutations() {
    for source in [
        // GA FreshnessPolicy & preview FreshnessPolicy
        r#"
from datetime import timedelta
import dagster as dg
from dagster import AssetSpec, FreshnessPolicy, apply_freshness_policy, asset
from dagster.preview.freshness import FreshnessPolicy as PreviewFP

@asset(freshness_policy=FreshnessPolicy.time_window(fail_window=timedelta(hours=1)))
def a() -> int: return 1

spec = AssetSpec("b", freshness_policy=dg.FreshnessPolicy.cron(deadline_cron="0 9 * * *", lower_bound_delta=timedelta(hours=1)))
updated = apply_freshness_policy(spec, PreviewFP.time_window(fail_window=timedelta(hours=2)))
raw = FreshnessPolicy()
"#,
        // Explicit None compatibility defaults
        r#"
from dagster import AssetOut, SourceAsset, asset, load_assets_from_modules, multi_asset
@asset(legacy_freshness_policy=None)
def a(): pass
@multi_asset(outs={"x": AssetOut(legacy_freshness_policy=None)})
def b(): pass
s = SourceAsset("raw", legacy_freshness_policy=None)
l = load_assets_from_modules([], legacy_freshness_policy=None)
"#,
        // Pack-imported lookalikes, relative imports, proxies, and non-call uses
        r"
import dagster
from dagster import LegacyFreshnessPolicy
def build_last_update_freshness_checks(**kw): return []
def custom_asset(**kw): return kw
class Proxy:
    def __getattr__(self, name): return lambda *a, **kw: None
proxy = Proxy()
x = build_last_update_freshness_checks(assets=[])
y = custom_asset(legacy_freshness_policy=object())
z = proxy.build_sensor_for_freshness_checks(freshness_checks=[])
class Sub(LegacyFreshnessPolicy): pass
def check(p: LegacyFreshnessPolicy) -> bool:
    return isinstance(p, LegacyFreshnessPolicy)
",
        "from .dagster import asset, build_last_update_freshness_checks\nbuild_last_update_freshness_checks()\nasset(legacy_freshness_policy=object())\n",
        "import dagster_k8s\ndef build_last_update_freshness_checks(): pass\nbuild_last_update_freshness_checks()\n",
        // Wildcard imports
        "from dagster import *\nbuild_last_update_freshness_checks(assets=[])\n",
        "from dagster import build_last_update_freshness_checks\nfrom other import *\nbuild_last_update_freshness_checks(assets=[])\n",
        "from dagster import asset\nfrom other import *\nasset(legacy_freshness_policy=object())\n",
        // Shadowing, global rebinding, class collisions, type params, and annotations
        "from dagster import build_last_update_freshness_checks\nbuild_last_update_freshness_checks = custom\nbuild_last_update_freshness_checks(assets=[])\n",
        "from dagster import build_last_update_freshness_checks\ndef swap():\n    global build_last_update_freshness_checks\n    build_last_update_freshness_checks = custom\nbuild_last_update_freshness_checks(assets=[])\n",
        "from dagster import build_last_update_freshness_checks\ndef f():\n    x = build_last_update_freshness_checks(assets=[])\n    build_last_update_freshness_checks = custom\n    return x\n",
        "from dagster import build_last_update_freshness_checks\ndef f[build_last_update_freshness_checks]():\n    return build_last_update_freshness_checks()\n",
        "from dagster import build_last_update_freshness_checks\nclass C:\n    x = build_last_update_freshness_checks()\n    def build_last_update_freshness_checks(self): pass\n",
        "from dagster import LegacyFreshnessPolicy\ntype Alias = LegacyFreshnessPolicy()\ndef f(x: LegacyFreshnessPolicy()) -> None: pass\n",
        // Module attribute monkeypatching (same alias, second alias, and write before from-import)
        "import dagster as dg\ndg.build_last_update_freshness_checks = custom\ndg.build_last_update_freshness_checks(assets=[])\n",
        "from datetime import timedelta\nimport dagster as dg\ndg.LegacyFreshnessPolicy = dg.FreshnessPolicy.time_window\nfrom dagster import LegacyFreshnessPolicy\np = LegacyFreshnessPolicy(fail_window=timedelta(hours=1))\n",
        "import dagster as dg\nimport dagster\ndg.build_last_update_freshness_checks = lambda: []\ndagster.build_last_update_freshness_checks()\n",
        "import dagster.components\ndagster.LegacyFreshnessPolicy = custom\nfrom dagster import LegacyFreshnessPolicy\nLegacyFreshnessPolicy()\n",
        "import dagster as dg\ndel dg.asset\ndg.asset(legacy_freshness_policy=object())\n",
        "import dagster as dg\ndg.deprecated = custom\nfrom dagster.deprecated import FreshnessPolicy\nFreshnessPolicy(maximum_lag_minutes=60)\n",
        "import dagster.deprecated as dep\ndep.FreshnessPolicy = custom\nfrom dagster.deprecated import FreshnessPolicy\nFreshnessPolicy(maximum_lag_minutes=60)\n",
        "import dagster as dg\nsetattr(dg, 'LegacyFreshnessPolicy', custom)\nfrom dagster import LegacyFreshnessPolicy\nLegacyFreshnessPolicy(maximum_lag_minutes=60)\n",
        "import dagster as dg\nsetattr(dg, attr_name, custom)\ndg.build_sensor_for_freshness_checks(freshness_checks=[])\n",
        "import dagster as dg\ndelattr(dg.deprecated, 'FreshnessPolicy')\ndg.deprecated.FreshnessPolicy(maximum_lag_minutes=60)\n",
    ] {
        let found = run_rule(FRESHNESS_RULE_ID, source);
        assert!(
            found.is_empty(),
            "expected clean:\n{source}\ngot: {found:?}"
        );
    }

    // Recheck shared is_api helper for env-var-in-configurable-resource across aliases and from-imports.
    for source in [
        "import os, dagster as dg\ndg.FilesystemIOManager = PlainClient\nfrom dagster import FilesystemIOManager\ndg.Definitions(resources={'io': FilesystemIOManager(base_dir=os.environ['DIR'])})\n",
        "import os as os2, os, dagster as dg\nos2.environ = settings\ndg.Definitions(resources={'io': dg.FilesystemIOManager(base_dir=os.environ['DIR'])})\n",
    ] {
        let found = run_rule(ENV_RULE_ID, source);
        assert!(
            found.is_empty(),
            "expected clean:\n{source}\ngot: {found:?}"
        );
    }
    let clean_alias = "import os as os2, os, dagster as dg\nos2.other = 1\ndg.Definitions(resources={'io': dg.FilesystemIOManager(base_dir=os.environ['DIR'])})\n";
    assert_eq!(run_rule(ENV_RULE_ID, clean_alias).len(), 1);
}
