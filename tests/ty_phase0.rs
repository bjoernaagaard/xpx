use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use ruff_db::Db as SourceDb;
use ruff_db::files::FileRootKind;
use ruff_db::system::{OsSystem, System, SystemPathBuf};
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_text_size::Ranged;
use xpx::types::{
    EnvironmentMode, FileFacts, FixLoopOutcome, OverlaySystem, ProbeId, TargetLoadError, TyConfig,
    TyTypeProvider, TypeProvider, TypeUncertainty, XpxDb, apply_fix_loop_with_db,
    build_ty_rayon_pool, collect_imported_side_effects, derive_src_roots,
    expr_matches_probe_with_caller_propagation, format_virtual_stub_path, has_prior_method_call,
    prove_parameter_via_callers, unique_reaching_call, virtual_stub_root_for,
};

#[path = "ty_phase0/phase2_helpers.rs"]
mod phase2_helpers;
#[path = "ty_phase0/polars_expressions.rs"]
mod polars_expressions;
#[path = "ty_phase0/typed_rules.rs"]
mod typed_rules;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempWorkspace {
    dir: PathBuf,
}

impl TempWorkspace {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "xpx_phase0_test_{label}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp workspace");
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, content).expect("write fixture file");
        path
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn offline_db(root: &Path) -> XpxDb {
    let cfg = TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(root.to_path_buf()),
        src_roots: vec![root.to_path_buf()],
        ..TyConfig::default()
    };
    XpxDb::new(&cfg).expect("init offline XpxDb")
}

fn curated_sample(rel: &str) -> Option<PathBuf> {
    let require = std::env::var("XPX_REQUIRE_GOLDEN").is_ok_and(|v| v == "1");
    let base = std::env::var_os("XPX_CURATED_RULES_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/curated"),
            PathBuf::from,
        );
    let path = base.join("samples").join(rel);
    if path.exists() {
        Some(path)
    } else {
        assert!(
            !require,
            "XPX_REQUIRE_GOLDEN=1 but sample is missing: {}",
            path.display()
        );
        None
    }
}

fn find_function<'ast>(
    module: &'ast ast::ModModule,
    name: &str,
) -> Option<&'ast ast::StmtFunctionDef> {
    module.body.iter().find_map(|stmt| match stmt {
        ast::Stmt::FunctionDef(func) if func.name.as_str() == name => Some(func),
        _ => None,
    })
}

fn find_method_calls<'ast>(stmts: &'ast [ast::Stmt], method: &str) -> Vec<&'ast ast::ExprCall> {
    struct Finder<'a, 'ast> {
        method: &'a str,
        out: Vec<&'ast ast::ExprCall>,
    }
    impl<'ast> Visitor<'ast> for Finder<'_, 'ast> {
        fn visit_expr(&mut self, expr: &'ast ast::Expr) {
            if let ast::Expr::Call(call) = expr
                && let ast::Expr::Attribute(attr) = call.func.as_ref()
                && attr.attr.as_str() == self.method
            {
                self.out.push(call);
            }
            walk_expr(self, expr);
        }
    }
    let mut finder = Finder {
        method,
        out: Vec::new(),
    };
    for stmt in stmts {
        finder.visit_stmt(stmt);
    }
    finder.out
}

fn find_named_calls<'ast>(stmts: &'ast [ast::Stmt], callee: &str) -> Vec<&'ast ast::Expr> {
    struct Finder<'a, 'ast> {
        callee: &'a str,
        out: Vec<&'ast ast::Expr>,
    }
    impl<'ast> Visitor<'ast> for Finder<'_, 'ast> {
        fn visit_expr(&mut self, expr: &'ast ast::Expr) {
            if let ast::Expr::Call(call) = expr
                && let ast::Expr::Name(name) = call.func.as_ref()
                && name.id.as_str() == self.callee
            {
                self.out.push(expr);
            }
            walk_expr(self, expr);
        }
    }
    let mut finder = Finder {
        callee,
        out: Vec::new(),
    };
    for stmt in stmts {
        finder.visit_stmt(stmt);
    }
    finder.out
}

fn find_name_loads<'ast>(stmts: &'ast [ast::Stmt], target: &str) -> Vec<&'ast ast::Expr> {
    struct Finder<'a, 'ast> {
        target: &'a str,
        out: Vec<&'ast ast::Expr>,
    }
    impl<'ast> Visitor<'ast> for Finder<'_, 'ast> {
        fn visit_expr(&mut self, expr: &'ast ast::Expr) {
            if let ast::Expr::Name(name) = expr
                && name.ctx.is_load()
                && name.id.as_str() == self.target
            {
                self.out.push(expr);
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut finder = Finder {
        target,
        out: Vec::new(),
    };
    for stmt in stmts {
        finder.visit_stmt(stmt);
    }
    finder.out
}

fn receiver_of(call: &ast::ExprCall) -> &ast::ExprName {
    call.func
        .as_attribute_expr()
        .and_then(|attr| attr.value.as_name_expr())
        .expect("method call on a variable")
}

fn create_fake_venv(ws: &TempWorkspace, venv_name: &str) -> (PathBuf, PathBuf) {
    let venv_root = ws.path().join(venv_name);
    fs::create_dir_all(&venv_root).expect("create venv root");
    fs::write(
        venv_root.join("pyvenv.cfg"),
        "home = /usr/bin\nversion = 3.12.4\n",
    )
    .expect("write pyvenv.cfg");
    let site_packages = if cfg!(windows) {
        venv_root.join("Lib").join("site-packages")
    } else {
        venv_root
            .join("lib")
            .join("python3.12")
            .join("site-packages")
    };
    fs::create_dir_all(&site_packages).expect("create site-packages");
    (venv_root, site_packages)
}

#[test]
fn scipy_stub_specific_result_classes_require_a_solver_producer() {
    let ws = TempWorkspace::new("scipy_stubs");
    let (python, site) = create_fake_venv(&ws, ".venv");
    let scipy = site.join("scipy-stubs");
    let optimize = scipy.join("optimize");
    fs::create_dir_all(&optimize).unwrap();
    fs::write(scipy.join("__init__.pyi"), "").unwrap();
    fs::write(
        optimize.join("__init__.pyi"),
        "from ._minimize import minimize as minimize, isotonic_regression as isotonic_regression\nfrom ._optimize import OptimizeResult as OptimizeResult\n",
    )
    .unwrap();
    fs::write(
        optimize.join("_optimize.pyi"),
        "class OptimizeResult:\n    x: float\n    success: bool\n",
    )
    .unwrap();
    fs::write(
        optimize.join("_minimize.pyi"),
        "from ._optimize import OptimizeResult as Base
class OptimizeResult(Base): ...
def minimize(f, x) -> OptimizeResult: ...
def isotonic_regression(y) -> OptimizeResult: ...
",
    )
    .unwrap();
    let source = "from scipy.optimize import OptimizeResult, minimize, isotonic_regression as iso
def solve(f) -> OptimizeResult:
    return minimize(f, 1)
x = solve(f).x
y = iso([1, 2]).x
";
    let path = ws.write("solver.py", source);
    let options = xpx::CheckOptions {
        python: Some(python),
        rule_set: xpx::registry::RuleSet::from_selectors(
            &["scipy/unchecked-solver-convergence".into()],
            &[],
        )
        .unwrap(),
        ..Default::default()
    };
    let report = xpx::check_paths(&[path], &options).unwrap();
    assert_eq!(report.diagnostics.len(), 1, "{report:?}");
    let hit = &report.diagnostics[0];
    assert_eq!(&source[hit.range], "solve(f).x");
    assert_eq!(&source[hit.evidence[0].range], "minimize(f, 1)");
    assert!(
        hit.evidence[0]
            .fact
            .to_string()
            .contains("scipy.optimize._minimize.OptimizeResult")
    );
}

#[test]
fn polars_lazy_subclasses_class_vs_instance_unions_and_return_inference() {
    let ws = TempWorkspace::new("polars_lazy");
    let file = ws.write(
        "lazy_checks.py",
        r#"
import polars as pl

class SubLF(pl.LazyFrame):
    pass

class DeepLF(SubLF):
    pass

def unannotated_builder():
    return pl.LazyFrame({"x": [1, 2]})

def check(
    mixed: pl.LazyFrame | pl.DataFrame,
    narrow_union: SubLF | pl.LazyFrame,
):
    lf = pl.LazyFrame({"x": [1, 2], "y": [3, 4]})
    df = lf.collect()
    re_lazy = df.lazy()
    expr = pl.col("x")
    sub = DeepLF()
    inferred = unannotated_builder()
    cls_obj = pl.LazyFrame
    _ = (lf, df, re_lazy, expr, sub, inferred, cls_obj, mixed, narrow_union)
"#,
    );

    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&file, false).expect("parse");
    let provider = TyTypeProvider::new(&db, loaded.program_file);
    assert!(!provider.is_semantic_model_initialized());

    let func = find_function(loaded.parsed().syntax(), "check").expect("check fn");
    let tuple_elems = match func.body.last().expect("final stmt") {
        ast::Stmt::Assign(a) => match a.value.as_ref() {
            ast::Expr::Tuple(t) => &t.elts,
            _ => panic!("expected tuple"),
        },
        _ => panic!("expected assign"),
    };

    // lf
    let lf_ev = provider.matches_probe(&tuple_elems[0], ProbeId::PolarsLazyFrame);
    assert!(lf_ev.matched, "lf should match LazyFrame: {lf_ev:?}");
    assert!(provider.is_semantic_model_initialized());
    assert!(
        lf_ev
            .matched_fqns
            .iter()
            .any(|f| f.matches("polars.lazyframe.frame", "LazyFrame"))
    );
    assert!(
        !provider
            .matches_probe(&tuple_elems[0], ProbeId::PolarsDataFrame)
            .matched
    );

    // df
    assert!(
        provider
            .matches_probe(&tuple_elems[1], ProbeId::PolarsDataFrame)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&tuple_elems[1], ProbeId::PolarsLazyFrame)
            .matched
    );

    // re_lazy = df.lazy()
    assert!(
        provider
            .matches_probe(&tuple_elems[2], ProbeId::PolarsLazyFrame)
            .matched
    );

    // expr = pl.col("x")
    assert!(
        provider
            .matches_probe(&tuple_elems[3], ProbeId::PolarsExpr)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&tuple_elems[3], ProbeId::PolarsLazyFrame)
            .matched
    );

    // transitive subclass DeepLF -> SubLF -> LazyFrame
    assert!(
        provider
            .matches_probe(&tuple_elems[4], ProbeId::PolarsLazyFrame)
            .matched
    );

    // ReturnTypeInference::Always on unannotated_builder()
    assert!(
        provider
            .matches_probe(&tuple_elems[5], ProbeId::PolarsLazyFrame)
            .matched
    );

    // class-vs-instance negative: pl.LazyFrame class object MUST NOT match instance probe
    let cls_ev = provider.matches_probe(&tuple_elems[6], ProbeId::PolarsLazyFrame);
    assert!(!cls_ev.matched);
    assert_eq!(cls_ev.uncertainty, TypeUncertainty::ClassObjectNotInstance);

    // mixed union pl.LazyFrame | pl.DataFrame MUST NOT match LazyFrame
    let mixed_ev = provider.matches_probe(&tuple_elems[7], ProbeId::PolarsLazyFrame);
    assert!(!mixed_ev.matched);
    assert_eq!(mixed_ev.uncertainty, TypeUncertainty::MixedUnion);

    // homogeneous subclass union SubLF | pl.LazyFrame DOES match LazyFrame
    assert!(
        provider
            .matches_probe(&tuple_elems[8], ProbeId::PolarsLazyFrame)
            .matched
    );

    // Also run against the real curated-rules samples/polars/lazy.py when present.
    if let Some(sample) = curated_sample("polars/lazy.py") {
        let sample_db = offline_db(sample.parent().expect("parent"));
        let sample_loaded = sample_db.load_target_file(&sample, false).expect("parse");
        let sample_provider = TyTypeProvider::new(&sample_db, sample_loaded.program_file);
        let collects = find_method_calls(&sample_loaded.parsed().syntax().body, "collect");
        assert_eq!(collects.len(), 3);
        for call in collects {
            let ast::Expr::Attribute(attr) = call.func.as_ref() else {
                panic!("expected attr");
            };
            assert!(
                sample_provider
                    .matches_probe(&attr.value, ProbeId::PolarsLazyFrame)
                    .matched
            );
        }
    }
}

#[test]
fn gradual_typing_negatives_never_match_sentinel_guarded_probes() {
    let ws = TempWorkspace::new("gradual_negatives");
    let file = ws.write(
        "gradual.py",
        r"
from typing import Any
import numpy as np
from numpy.typing import NDArray
from nonexistent_third_party import UnresolvedBase

class Mine(UnresolvedBase):
    pass

def check(
    unknown_param,
    any_param: Any,
    any_arr: NDArray[Any],
    bare_arr: np.ndarray,
):
    mine = Mine()
    _ = (unknown_param, any_param, mine, any_arr, bare_arr)
",
    );

    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&file, false).expect("parse");
    let provider = TyTypeProvider::new(&db, loaded.program_file);
    let func = find_function(loaded.parsed().syntax(), "check").expect("check fn");
    let tuple_elems = match func.body.last().expect("final stmt") {
        ast::Stmt::Assign(a) => match a.value.as_ref() {
            ast::Expr::Tuple(t) => &t.elts,
            _ => panic!("expected tuple"),
        },
        _ => panic!("expected assign"),
    };

    for (idx, label) in [
        (0, "Unknown"),
        (1, "Any"),
        (2, "Mine(UnresolvedBase)"),
        (3, "NDArray[Any]"),
        (4, "bare np.ndarray"),
    ] {
        let expr = &tuple_elems[idx];
        let pl_ev = provider.matches_probe(expr, ProbeId::PolarsLazyFrame);
        assert!(
            !pl_ev.matched,
            "{label} must NOT match PolarsLazyFrame: {pl_ev:?}"
        );
        let np_ev = provider.matches_probe(expr, ProbeId::NumpyNdarrayFloat64);
        assert!(
            !np_ev.matched,
            "{label} must NOT match NumpyNdarrayFloat64: {np_ev:?}"
        );
        let (fqns, _) = provider.nominal_fqns(expr);
        assert!(
            !fqns.iter().any(|f| f.module.starts_with("ty_extensions")),
            "{label} leaked ty_extensions._internal: {fqns:?}"
        );
    }

    // Verify display_detail_fqns also flags NDArray[Any] and bare np.ndarray as Dynamic/non-float64.
    let (any_arr_details, any_arr_unc) = provider.display_detail_fqns(&tuple_elems[3]);
    assert!(
        !any_arr_details.iter().any(|f| f.name == "float64"),
        "NDArray[Any] must not report float64: {any_arr_details:?}"
    );
    assert_eq!(any_arr_unc, TypeUncertainty::Dynamic);

    let (bare_arr_details, _) = provider.display_detail_fqns(&tuple_elems[4]);
    assert!(
        !bare_arr_details.iter().any(|f| f.name == "float64"),
        "bare np.ndarray must not report float64: {bare_arr_details:?}"
    );
}

#[test]
fn stub_precedence_offline_untyped_and_typed_parity() {
    // (a) Offline fallback mounts bundled stubs; missing attribute returns Unknown/unmatched.
    let ws_off = TempWorkspace::new("stub_offline");
    let off_file = ws_off.write(
        "offline.py",
        r"
import polars as pl
lf = pl.LazyFrame()
missing = pl.nonexistent_method_xyz()
_ = (lf, missing)
",
    );
    let db_off = offline_db(ws_off.path());
    assert!(db_off.mounted_stub_libraries().contains("polars"));
    let loaded_off = db_off.load_target_file(&off_file, false).expect("parse");
    let prov_off = TyTypeProvider::new(&db_off, loaded_off.program_file);
    let off_loads_lf = find_name_loads(&loaded_off.parsed().syntax().body, "lf");
    let off_loads_missing = find_name_loads(&loaded_off.parsed().syntax().body, "missing");
    assert!(
        prov_off
            .matches_probe(off_loads_lf[0], ProbeId::PolarsLazyFrame)
            .matched
    );
    let missing_ev = prov_off.matches_probe(off_loads_missing[0], ProbeId::PolarsLazyFrame);
    assert!(!missing_ev.matched);

    // (b) Untyped installed package (`pandas` without `py.typed` or `pandas-stubs`):
    // bundled `pandas-stubs` mounts and infers `pd.DataFrame` cleanly.
    let ws_untyped = TempWorkspace::new("stub_untyped_pandas");
    let (venv_untyped, sp_untyped) = create_fake_venv(&ws_untyped, ".venv");
    fs::create_dir_all(sp_untyped.join("pandas")).expect("create untyped pandas");
    fs::write(
        sp_untyped.join("pandas").join("__init__.py"),
        "def concat(objs): return objs\n",
    )
    .expect("write untyped pandas");
    let pd_file = ws_untyped.write(
        "app.py",
        "import pandas as pd\ndf = pd.DataFrame()\n_ = df\n",
    );
    let db_untyped = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv_untyped),
        project_root: Some(ws_untyped.path().to_path_buf()),
        src_roots: vec![ws_untyped.path().to_path_buf()],
        ..TyConfig::default()
    })
    .expect("init explicit venv db");
    assert!(
        db_untyped.mounted_stub_libraries().contains("pandas"),
        "untyped pandas should activate bundled pandas-stubs"
    );
    let loaded_pd = db_untyped.load_target_file(&pd_file, false).expect("parse");
    let prov_pd = TyTypeProvider::new(&db_untyped, loaded_pd.program_file);
    let df_loads = find_name_loads(&loaded_pd.parsed().syntax().body, "df");
    assert!(
        prov_pd
            .matches_probe(df_loads[0], ProbeId::PandasDataFrame)
            .matched
    );

    // (c) Installed typed package (`polars` with `py.typed`): bundled stub MUST NOT mount,
    // and inferred types WITH bundled stubs enabled MUST equal those WITHOUT bundled stubs.
    let ws_typed = TempWorkspace::new("stub_typed_parity");
    let (venv_typed, sp_typed) = create_fake_venv(&ws_typed, ".venv");
    let pl_pkg = sp_typed.join("polars");
    fs::create_dir_all(pl_pkg.join("lazyframe")).expect("create typed polars");
    fs::write(pl_pkg.join("py.typed"), "").expect("write py.typed");
    fs::write(
        pl_pkg.join("lazyframe").join("frame.py"),
        "class LazyFrame:\n    def real_typed_only_method(self) -> int: return 1\n",
    )
    .expect("write frame.py");
    fs::write(pl_pkg.join("lazyframe").join("__init__.py"), "").expect("write init");
    fs::write(
        pl_pkg.join("__init__.py"),
        "from polars.lazyframe.frame import LazyFrame\n",
    )
    .expect("write polars init");
    let parity_file = ws_typed.write(
        "parity.py",
        "import polars as pl\nlf = pl.LazyFrame()\nx = lf.real_typed_only_method()\n_ = (lf, x)\n",
    );
    let db_with_bundle = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv_typed.clone()),
        project_root: Some(ws_typed.path().to_path_buf()),
        src_roots: vec![ws_typed.path().to_path_buf()],
        enable_bundled_stubs: true,
        ..TyConfig::default()
    })
    .expect("init db with bundle");
    let db_no_bundle = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv_typed),
        project_root: Some(ws_typed.path().to_path_buf()),
        src_roots: vec![ws_typed.path().to_path_buf()],
        enable_bundled_stubs: false,
        ..TyConfig::default()
    })
    .expect("init db without bundle");
    assert!(
        !db_with_bundle.mounted_stub_libraries().contains("polars"),
        "typed installed polars must NOT mount bundled polars-stubs"
    );
    let l1 = db_with_bundle
        .load_target_file(&parity_file, false)
        .expect("parse");
    let l2 = db_no_bundle
        .load_target_file(&parity_file, false)
        .expect("parse");
    let p1 = TyTypeProvider::new(&db_with_bundle, l1.program_file);
    let p2 = TyTypeProvider::new(&db_no_bundle, l2.program_file);
    let x1 = find_name_loads(&l1.parsed().syntax().body, "x")[0];
    let x2 = find_name_loads(&l2.parsed().syntax().body, "x")[0];
    assert_eq!(p1.display_type(x1), Some("int".to_string()));
    assert_eq!(p1.display_type(x1), p2.display_type(x2));
    let lf1 = find_name_loads(&l1.parsed().syntax().body, "lf")[0];
    let lf2 = find_name_loads(&l2.parsed().syntax().body, "lf")[0];
    assert_eq!(
        p1.matches_probe(lf1, ProbeId::PolarsLazyFrame),
        p2.matches_probe(lf2, ProbeId::PolarsLazyFrame)
    );
    assert!(p1.matches_probe(lf1, ProbeId::PolarsLazyFrame).matched);
}

#[test]
fn stub_precedence_user_stubs_and_local_shadowing() {
    // (d) User-installed `<pkg>-stubs` in site-packages takes precedence over bundled stubs.
    let ws_user_stubs = TempWorkspace::new("stub_user_stubs");
    let (venv_us, sp_us) = create_fake_venv(&ws_user_stubs, ".venv");
    fs::create_dir_all(sp_us.join("polars-stubs")).expect("create user polars-stubs");
    fs::write(
        sp_us.join("polars-stubs").join("__init__.pyi"),
        "class LazyFrame:\n    def user_stub_method(self) -> str: ...\n",
    )
    .expect("write user stub");
    let us_file = ws_user_stubs.write(
        "user_stub_app.py",
        "import polars as pl\nout = pl.LazyFrame().user_stub_method()\n_ = out\n",
    );
    let db_us = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv_us),
        project_root: Some(ws_user_stubs.path().to_path_buf()),
        src_roots: vec![ws_user_stubs.path().to_path_buf()],
        ..TyConfig::default()
    })
    .expect("init user-stubs db");
    assert!(!db_us.mounted_stub_libraries().contains("polars"));
    let l_us = db_us.load_target_file(&us_file, false).expect("parse");
    let p_us = TyTypeProvider::new(&db_us, l_us.program_file);
    let out_load = find_name_loads(&l_us.parsed().syntax().body, "out")[0];
    assert_eq!(p_us.display_type(out_load), Some("str".to_string()));

    // (e) Local first-party `polars.py` AND `polars/__init__.py` shadowing MUST disable bundled stub.
    for (label, shadow_rel) in [
        ("local_file", "polars.py"),
        ("local_pkg", "polars/__init__.py"),
    ] {
        let ws_shadow = TempWorkspace::new(label);
        ws_shadow.write(
            shadow_rel,
            "class LocalThing:\n    def tag(self) -> bytes: return b'ok'\n",
        );
        let app = ws_shadow.write(
            "main.py",
            "import polars\nres = polars.LocalThing().tag()\n_ = res\n",
        );
        let db_shadow = offline_db(ws_shadow.path());
        assert!(
            !db_shadow.mounted_stub_libraries().contains("polars"),
            "{label} must suppress bundled polars-stubs"
        );
        let l_sh = db_shadow.load_target_file(&app, false).expect("parse");
        let p_sh = TyTypeProvider::new(&db_shadow, l_sh.program_file);
        let res_load = find_name_loads(&l_sh.parsed().syntax().body, "res")[0];
        assert_eq!(p_sh.display_type(res_load), Some("bytes".to_string()));
    }
}

#[test]
fn plotly_binding_stand_ins_and_engine_caller_propagation() {
    // 1. samples/plotly/binding.py: real plotly figures vs local Drawing/px/go stand-ins.
    if let Some(binding_path) = curated_sample("plotly/binding.py") {
        let db = offline_db(binding_path.parent().expect("parent"));
        let loaded = db.load_target_file(&binding_path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let fig_vars =
            find_function(loaded.parsed().syntax(), "figure_variables").expect("figure_variables");
        let calls = find_method_calls(&fig_vars.body, "update_xaxes");
        // Line 68: fig = express.scatter(...) -> MATCH
        // Line 70: fig = Drawing() -> NO MATCH
        // Line 72: fig = make_subplots(...) -> MATCH
        // Line 74: drawing = px.scatter(...) (local px) -> NO MATCH
        // Line 79: for fig in [express.scatter(...), Drawing()] -> NO MATCH (mixed union)
        assert_eq!(calls.len(), 5);
        let results: Vec<bool> = calls
            .iter()
            .map(|c| {
                let ast::Expr::Attribute(attr) = c.func.as_ref() else {
                    panic!("expected attr");
                };
                provider
                    .matches_probe(&attr.value, ProbeId::PlotlyFigure)
                    .matched
            })
            .collect();
        assert_eq!(results, vec![true, false, true, false, false]);
    }

    // 2. samples/plotly/engine.py: direct inference + intra-file caller-argument propagation.
    if let Some(engine_path) = curated_sample("plotly/engine.py") {
        let db = offline_db(engine_path.parent().expect("parent"));
        let loaded = db.load_target_file(&engine_path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let facts = FileFacts::new(&provider, loaded.parsed());
        let module = loaded.parsed().syntax();

        // Positive cases: annotated tilt, unannotated grid, cut, kw-only frame, outer->inner chain.
        for fn_name in ["tilt", "grid", "frame", "inner"] {
            let func = find_function(module, fn_name).expect(fn_name);
            let calls = find_method_calls(&func.body, "update_xaxes");
            assert_eq!(calls.len(), 1, "{fn_name} should have 1 update_xaxes call");
            let ast::Expr::Attribute(attr) = calls[0].func.as_ref() else {
                panic!("expected attr");
            };
            let ev = expr_matches_probe_with_caller_propagation(
                &facts,
                Some(func),
                &attr.value,
                ProbeId::PlotlyFigure,
            );
            assert!(ev.matched, "{fn_name} should prove PlotlyFigure: {ev:?}");
        }

        // `cut(chart)` receives ONLY `px.bar(...)` -> proven via caller propagation.
        let cut_fn = find_function(module, "cut").expect("cut");
        let cut_calls = find_method_calls(&cut_fn.body, "update_yaxes");
        let ast::Expr::Attribute(cut_attr) = cut_calls[0].func.as_ref() else {
            panic!("expected attr");
        };
        let ast::Expr::Name(cut_name) = cut_attr.value.as_ref() else {
            panic!("expected name");
        };
        let cut_prov = prove_parameter_via_callers(
            &facts,
            cut_fn,
            cut_name,
            |arg| matches!(arg, ast::Expr::Call(c) if matches!(c.func.as_ref(), ast::Expr::Attribute(a) if a.attr.as_str() == "bar")),
        );
        assert!(
            cut_prov.proven,
            "cut should prove px.bar caller: {cut_prov:?}"
        );

        // `not_bars(chart)` receives both `px.bar(...)` and `px.scatter(...)` -> rejected!
        let not_bars_fn = find_function(module, "not_bars").expect("not_bars");
        let nb_calls = find_method_calls(&not_bars_fn.body, "update_yaxes");
        let ast::Expr::Attribute(nb_attr) = nb_calls[0].func.as_ref() else {
            panic!("expected attr");
        };
        let ast::Expr::Name(nb_name) = nb_attr.value.as_ref() else {
            panic!("expected name");
        };
        let nb_prov = prove_parameter_via_callers(
            &facts,
            not_bars_fn,
            nb_name,
            |arg| matches!(arg, ast::Expr::Call(c) if matches!(c.func.as_ref(), ast::Expr::Attribute(a) if a.attr.as_str() == "bar")),
        );
        assert!(!nb_prov.proven);
        assert_eq!(nb_prov.uncertainty, TypeUncertainty::MixedUnion);

        // Negative cases: mixed, never_called, handed_on, rebound, spread, defaulted, wrapped.
        for fn_name in [
            "mixed",
            "never_called",
            "handed_on",
            "rebound",
            "spread",
            "defaulted",
            "wrapped",
        ] {
            let func = find_function(module, fn_name).expect(fn_name);
            let calls = find_method_calls(&func.body, "update_xaxes");
            for call in calls {
                let ast::Expr::Attribute(attr) = call.func.as_ref() else {
                    panic!("expected attr");
                };
                let ev = expr_matches_probe_with_caller_propagation(
                    &facts,
                    Some(func),
                    &attr.value,
                    ProbeId::PlotlyFigure,
                );
                assert!(
                    !ev.matched,
                    "negative case `{fn_name}` must NOT match PlotlyFigure: {ev:?}"
                );
            }
        }
    }
}

#[test]
fn numpy_float_dtype_and_reductions_proofs() {
    if let Some(float_path) = curated_sample("python/float_dtype.py") {
        let db = offline_db(float_path.parent().expect("parent"));
        let loaded = db.load_target_file(&float_path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let module = loaded.parsed().syntax();

        // numpy_mean_once(array: NDArray[np.float64]): matches NumpyNdarrayFloat64 AND
        // display_detail_fqns extracts concrete numpy.float64 (note: NDArray's _ShapeType is Any).
        let f64_fn = find_function(module, "numpy_mean_once").expect("numpy_mean_once");
        let f64_loads = find_name_loads(&f64_fn.body, "array");
        let f64_ev = provider.matches_probe(f64_loads[0], ProbeId::NumpyNdarrayFloat64);
        assert!(
            f64_ev.matched,
            "NDArray[np.float64] should match: {f64_ev:?}"
        );
        assert_eq!(f64_ev.uncertainty, TypeUncertainty::None);
        let (details, _unc) = provider.display_detail_fqns(f64_loads[0]);
        assert!(details.iter().any(|f| f.matches("numpy", "float64")));
        assert!(!details.iter().any(|f| f.matches("numpy", "float32")));

        // narrow_values(values: NDArray[np.float32]): matches Float32, NOT Float64
        let f32_fn = find_function(module, "narrow_values").expect("narrow_values");
        let f32_loads = find_name_loads(&f32_fn.body, "values");
        assert!(
            provider
                .matches_probe(f32_loads[0], ProbeId::NumpyNdarrayFloat32)
                .matched
        );
        assert!(
            !provider
                .matches_probe(f32_loads[0], ProbeId::NumpyNdarrayFloat64)
                .matched
        );

        // caller_dtype_mean(array: np.ndarray): bare ndarray matches NEITHER float64 nor float32
        let bare_fn = find_function(module, "caller_dtype_mean").expect("caller_dtype_mean");
        let bare_loads = find_name_loads(&bare_fn.body, "array");
        assert!(
            !provider
                .matches_probe(bare_loads[0], ProbeId::NumpyNdarrayFloat64)
                .matched
        );
        assert!(
            !provider
                .matches_probe(bare_loads[0], ProbeId::NumpyNdarrayFloat32)
                .matched
        );

        // float64_draws: grid = np.zeros(size) infers NDArray[np.float64]
        let draws_fn = find_function(module, "float64_draws").expect("float64_draws");
        let grid_loads = find_name_loads(&draws_fn.body, "grid");
        assert!(
            provider
                .matches_probe(grid_loads[0], ProbeId::NumpyNdarrayFloat64)
                .matched
        );
    }

    if let Some(red_path) = curated_sample("numpy/reductions-and-linalg.py") {
        let db = offline_db(red_path.parent().expect("parent"));
        let loaded = db.load_target_file(&red_path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let guarded_fn =
            find_function(loaded.parsed().syntax(), "sort_then_select_guarded").expect("fn");
        let loads = find_name_loads(&guarded_fn.body, "guarded");
        assert!(
            provider
                .matches_probe(loads[0], ProbeId::NumpyNdarrayFloat64)
                .matched
        );
    }
}

#[test]
fn plotly_engine_imports_and_package_init_real_module_resolution() {
    if let Some(alone) = curated_sample("plotly/engine_imports/alone.py") {
        let dir = alone.parent().expect("dir");
        let db = offline_db(dir);

        let check_file = |name: &str| {
            let loaded = db.load_target_file(&dir.join(name), false).expect("parse");
            collect_imported_side_effects(&db, loaded.program_file)
        };

        let alone_fx = check_file("alone.py");
        assert!(!alone_fx.plotly_global_template.may_be_set());
        assert!(!alone_fx.plotly_express_template.may_be_set());

        let direct_fx = check_file("direct.py");
        assert!(direct_fx.plotly_global_template.is_definite());

        let two_steps_fx = check_file("two_steps.py");
        assert!(two_steps_fx.plotly_global_template.is_definite());

        let express_only_fx = check_file("express_only.py");
        assert!(express_only_fx.plotly_express_template.is_definite());
        assert!(!express_only_fx.plotly_global_template.may_be_set());

        // express_misses_go.py sets px.defaults.template (express-only), NOT pio.templates.default!
        let misses_go_fx = check_file("express_misses_go.py");
        assert!(misses_go_fx.plotly_express_template.is_definite());
        assert!(!misses_go_fx.plotly_global_template.may_be_set());
    }

    if let Some(charts) = curated_sample("plotly/engine_package/charts.py") {
        // src_root MUST be the parent of `engine_package/` so `engine_package` is a package.
        let pkg_dir = charts.parent().expect("pkg_dir");
        let src_root = pkg_dir.parent().expect("src_root");
        let derived = derive_src_roots(None, std::slice::from_ref(&charts));
        assert!(
            derived.iter().any(|r| r.as_std_path() == src_root),
            "derive_src_roots should climb above __init__.py package: {derived:?}"
        );

        let db = offline_db(src_root);
        for file_name in ["charts.py", "tables.py"] {
            let loaded = db
                .load_target_file(&pkg_dir.join(file_name), false)
                .expect("parse");
            let fx = collect_imported_side_effects(&db, loaded.program_file);
            assert!(
                fx.plotly_global_template.is_definite(),
                "{file_name} should inherit pio.templates.default from engine_package/__init__.py: {fx:?}"
            );
        }
    }
}

#[test]
fn statsmodels_pandas_skfolio_and_cvxpy_proofs() {
    // 1. statsmodels/bad.py:36-51
    if let Some(path) = curated_sample("statsmodels/bad.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let facts = FileFacts::new(&provider, loaded.parsed());
        let compare_fn = find_function(loaded.parsed().syntax(), "compare").expect("compare");
        let calls = find_method_calls(&compare_fn.body, "compare_f_test");
        assert_eq!(calls.len(), 6);
        let ast::Expr::Attribute(attr_pinv) = calls[2].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(&attr_pinv.value, ProbeId::StatsmodelsRegressionResults)
                .matched
        );
        let origin_call =
            unique_reaching_call(&facts, &attr_pinv.value).expect("reaching call for full");
        assert_eq!(origin_call.arguments.args.len(), 2);
        let ast::Expr::Attribute(attr_robust) = calls[5].func.as_ref() else {
            panic!("expected attr");
        };
        let robust_call =
            unique_reaching_call(&facts, &attr_robust.value).expect("reaching call for robustcov");
        assert!(robust_call.arguments.find_keyword("cov_type").is_some());
    }

    // 2. pandas/broken-on-pandas-3.py:83-104
    if let Some(path) = curated_sample("pandas/broken-on-pandas-3.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let shared_fn =
            find_function(loaded.parsed().syntax(), "inplace_on_a_shared_frame").expect("fn");
        let fillnas = find_method_calls(&shared_fn.body, "fillna");
        let ast::Expr::Attribute(attr) = fillnas[0].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(&attr.value, ProbeId::PandasDataFrame)
                .matched
        );
        assert!(has_prior_method_call(
            &provider,
            &shared_fn.body,
            receiver_of(fillnas[0]),
            "groupby",
            fillnas[0].range(),
            |_| true,
        ));
    }

    // 3. skfolio/metadata.py:14-19
    if let Some(path) = curated_sample("skfolio/metadata.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let facts = FileFacts::new(&provider, loaded.parsed());
        let meta_fn = find_function(loaded.parsed().syntax(), "metadata").expect("metadata");
        let fit_calls = find_method_calls(&meta_fn.body, "fit");
        assert_eq!(fit_calls.len(), 4);
        let ast::Expr::Attribute(mr_attr) = fit_calls[0].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(&mr_attr.value, ProbeId::SkfolioMeanRisk)
                .matched
        );
        let mr_call = mr_attr.value.as_call_expr().expect("MeanRisk(...)");
        let prior_kw = mr_call
            .arguments
            .find_keyword("prior_estimator")
            .expect("prior_estimator");
        let prior_origin =
            unique_reaching_call(&facts, &prior_kw.value).expect("EmpiricalPrior(...)");
        assert!(
            prior_origin
                .arguments
                .find_keyword("covariance_estimator")
                .is_some()
        );
    }

    // 4. cvxpy/mixed.py:5-38
    if let Some(path) = curated_sample("cvxpy/mixed.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let module = loaded.parsed().syntax();

        let vec_fn = find_function(module, "unrelated_vec").expect("unrelated_vec");
        let vec_calls = find_named_calls(&vec_fn.body, "vec");
        assert!(
            provider
                .matches_probe(vec_calls[0], ProbeId::CvxpyExpression)
                .matched
        );

        let local_fn =
            find_function(module, "locally_imported_reshape").expect("locally_imported_reshape");
        let reshape_calls = find_named_calls(&local_fn.body, "array_reshape");
        assert_eq!(reshape_calls.len(), 3);
        let cp_matches: Vec<bool> = reshape_calls
            .iter()
            .map(|c| provider.matches_probe(c, ProbeId::CvxpyExpression).matched)
            .collect();
        assert_eq!(cp_matches, vec![true, false, true]);
    }
}

#[test]
fn lightgbm_xgboost_and_nixtla_contracts_proofs() {
    // 5. lightgbm/bad.py:50-60 & xgboost/bad.py:45-54
    if let Some(path) = curated_sample("lightgbm/bad.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let pred_fn = find_function(loaded.parsed().syntax(), "prediction").expect("prediction");
        let preds = find_method_calls(&pred_fn.body, "predict");
        let ast::Expr::Attribute(attr) = preds[0].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(&attr.value, ProbeId::LightgbmBooster)
                .matched
        );
    }
    if let Some(path) = curated_sample("xgboost/bad.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let facts = FileFacts::new(&provider, loaded.parsed());
        let pred_fn =
            find_function(loaded.parsed().syntax(), "native_predictions").expect("native_preds");
        let preds = find_method_calls(&pred_fn.body, "predict");
        let ast::Expr::Attribute(attr) = preds[0].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(&attr.value, ProbeId::XgboostBooster)
                .matched
        );
        let train_call = unique_reaching_call(&facts, &attr.value).expect("xgb.train");
        assert!(
            train_call
                .arguments
                .find_keyword("early_stopping_rounds")
                .is_some()
        );
    }

    // 6. nixtla/contracts.py:30-57 (non-rebinding state mutations)
    if let Some(path) = curated_sample("nixtla/contracts.py") {
        let db = offline_db(path.parent().expect("parent"));
        let loaded = db.load_target_file(&path, false).expect("parse");
        let provider = TyTypeProvider::new(&db, loaded.program_file);
        let module = loaded.parsed().syntax();

        let ml_fn = find_function(module, "ml_intervals").expect("ml_intervals");
        let ml_preds = find_method_calls(&ml_fn.body, "predict");
        assert_eq!(ml_preds.len(), 2);
        let ast::Expr::Attribute(attr0) = ml_preds[0].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(&attr0.value, ProbeId::MlforecastMLForecast)
                .matched
        );
        assert!(!has_prior_method_call(
            &provider,
            &ml_fn.body,
            receiver_of(ml_preds[0]),
            "fit",
            ml_preds[0].range(),
            |c| c.arguments.find_keyword("prediction_intervals").is_some(),
        ));
        assert!(has_prior_method_call(
            &provider,
            &ml_fn.body,
            receiver_of(ml_preds[1]),
            "fit",
            ml_preds[1].range(),
            |c| c.arguments.find_keyword("prediction_intervals").is_some(),
        ));

        let sf_bad = find_function(module, "fitted_for_reconciliation").expect("sf_bad");
        let sf_good =
            find_function(module, "fitted_for_reconciliation_corrected").expect("sf_good");
        let sf_bad_call = find_method_calls(&sf_bad.body, "forecast_fitted_values")[0];
        let sf_good_call = find_method_calls(&sf_good.body, "forecast_fitted_values")[0];
        let is_fitted_true = |c: &ast::ExprCall| {
            c.arguments
                .find_keyword("fitted")
                .is_some_and(|kw| matches!(&kw.value, ast::Expr::BooleanLiteral(b) if b.value))
        };
        assert!(!has_prior_method_call(
            &provider,
            &sf_bad.body,
            receiver_of(sf_bad_call),
            "forecast",
            sf_bad_call.range(),
            is_fitted_true,
        ));
        assert!(has_prior_method_call(
            &provider,
            &sf_good.body,
            receiver_of(sf_good_call),
            "forecast",
            sf_good_call.range(),
            is_fitted_true,
        ));

        let rec_fn = find_function(module, "reconcile").expect("reconcile");
        let rec_calls = find_method_calls(&rec_fn.body, "reconcile");
        let ast::Expr::Attribute(hrec_attr) = rec_calls[0].func.as_ref() else {
            panic!("expected attr");
        };
        assert!(
            provider
                .matches_probe(
                    &hrec_attr.value,
                    ProbeId::HierarchicalforecastReconciliation
                )
                .matched
        );
    }
}

#[test]
fn syntax_errors_read_errors_notebook_preservation_and_fix_override_convergence() {
    let ws = TempWorkspace::new("correctness");

    // 1. Syntax error preservation
    let bad_py = ws.write("syntax_err.py", "def broken(:\n    pass\n");
    let mut db = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(ws.path().to_path_buf()),
        src_roots: vec![ws.path().to_path_buf()],
        disable_eviction: false,
        ..TyConfig::default()
    })
    .expect("init db");
    let err = db.load_target_file(&bad_py, false);
    assert!(matches!(err, Err(TargetLoadError::Syntax(_))));
    let fix_bad = apply_fix_loop_with_db(&mut db, &bad_py, 3, |_, _| Some("x = 1\n".to_string()))
        .expect("fix call");
    assert_eq!(fix_bad, FixLoopOutcome::SkippedSyntaxError);
    assert_eq!(
        fs::read_to_string(&bad_py).expect("read"),
        "def broken(:\n    pass\n"
    );

    // 2. Unreadable / missing file reporting (NEVER empty clean source)
    let missing_py = ws.path().join("does_not_exist.py");
    assert!(matches!(
        db.load_target_file(&missing_py, false),
        Err(TargetLoadError::Io(_))
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let unreadable = ws.write("unreadable.py", "x = 1\n");
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).expect("chmod 000");
        let is_root = fs::read_to_string(&unreadable).is_ok();
        if !is_root {
            assert!(matches!(
                db.load_target_file(&unreadable, false),
                Err(TargetLoadError::Io(_))
            ));
        }
        let _ = fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644));
    }

    // 3. `.ipynb` byte-for-byte preservation under `--fix`
    let nb_bytes =
        b"{\n \"cells\": [{\"cell_type\": \"code\", \"metadata\": {}, \"source\": [\"x = 1\\n\"]}],\n \"metadata\": {},\n \"nbformat\": 4,\n \"nbformat_minor\": 5\n}\n";
    let nb_path = ws.path().join("analysis.ipynb");
    fs::write(&nb_path, nb_bytes).expect("write ipynb");
    let nb_outcome =
        apply_fix_loop_with_db(&mut db, &nb_path, 3, |_, _| Some("x = 2\n".to_string()))
            .expect("ipynb fix outcome");
    assert_eq!(nb_outcome, FixLoopOutcome::RejectedNotebook);
    assert_eq!(fs::read(&nb_path).expect("read ipynb"), nb_bytes);

    // 4. `set_source_text_override` convergence & rollback of invalid syntax
    let fix_py = ws.write(
        "fixable.py",
        "import polars as pl\nlf = pl.LazyFrame()\nlf.collect().lazy()\n",
    );
    let outcome = apply_fix_loop_with_db(&mut db, &fix_py, 5, |db, loaded| {
        let src = loaded.source.as_str();
        if src.contains("lf.collect().lazy()") {
            let provider = TyTypeProvider::new(db, loaded.program_file);
            let collects = find_method_calls(&loaded.parsed().syntax().body, "collect");
            let ast::Expr::Attribute(attr) = collects[0].func.as_ref() else {
                return None;
            };
            if provider
                .matches_probe(&attr.value, ProbeId::PolarsLazyFrame)
                .matched
            {
                return Some(src.replace("lf.collect().lazy()", "lf"));
            }
        }
        None
    })
    .expect("convergent fix");
    assert_eq!(
        outcome,
        FixLoopOutcome::Completed {
            iterations_applied: 1,
            rolled_back: false,
            final_source: "import polars as pl\nlf = pl.LazyFrame()\nlf\n".to_string(),
        }
    );

    // Invalid candidate rolls back without touching disk.
    let rollback_py = ws.write("rollback.py", "x = 1\n");
    let rb = apply_fix_loop_with_db(&mut db, &rollback_py, 3, |_, _| {
        Some("def invalid(:\n".to_string())
    })
    .expect("rollback");
    assert_eq!(
        rb,
        FixLoopOutcome::Completed {
            iterations_applied: 0,
            rolled_back: true,
            final_source: "x = 1\n".to_string(),
        }
    );
    assert_eq!(fs::read_to_string(&rollback_py).expect("read"), "x = 1\n");
}

#[test]
fn site_packages_explicit_target_retains_tokens_single_parse() {
    let ws = TempWorkspace::new("site_packages_single_parse");
    let (venv_root, sp_dir) = create_fake_venv(&ws, ".venv");
    let target = sp_dir.join("third_party_mod.py");
    fs::write(
        &target,
        "import polars as pl\nlf = pl.LazyFrame()\n_ = lf\n",
    )
    .expect("write target");

    let db = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv_root),
        project_root: Some(ws.path().to_path_buf()),
        src_roots: vec![ws.path().to_path_buf()],
        ..TyConfig::default()
    })
    .expect("init db");

    // Before registering as explicit target, its enclosing root is `SitePackages`.
    let raw_sys = SystemPathBuf::from_path_buf(target.clone()).expect("utf8");
    let sys_target = db
        .system()
        .canonicalize_path(&raw_sys)
        .expect("canonicalize via System");
    let before_root = db
        .files()
        .root(&db, &sys_target)
        .expect("site-packages root");
    assert_eq!(
        before_root.kind_at_time_of_creation(&db),
        FileRootKind::SitePackages
    );

    // Pre-registering explicit targets upgrades the exact path's root to `Project` BEFORE any
    // worker imports or parses it, ensuring `TokenRetention::Keep` (zero reparse on `.tokens()`).
    db.register_explicit_targets(std::slice::from_ref(&target));
    let after_root = db.files().root(&db, &sys_target).expect("project root");
    assert_eq!(
        after_root.kind_at_time_of_creation(&db),
        FileRootKind::Project
    );
    let loaded = db.load_target_file(&target, false).expect("parse");
    assert!(!loaded.parsed().tokens(&db).is_empty());
}

#[test]
fn deterministic_single_worker_vs_multi_worker_rayon_json_output() {
    let ws = TempWorkspace::new("determinism");
    let mut paths = Vec::new();
    for i in 0..16 {
        let p = ws.write(
            &format!("mod_{i:02}.py"),
            &format!(
                "import polars as pl\nimport pandas as pd\nlf_{i} = pl.LazyFrame()\ndf_{i} = pd.DataFrame()\n_ = (lf_{i}, df_{i})\n"
            ),
        );
        paths.push(p);
    }

    let run_with_threads = |threads: usize| -> String {
        let db = offline_db(ws.path());
        let pool = build_ty_rayon_pool(threads).expect("build pool");
        let paths_slice: &[PathBuf] = &paths;
        let mut records: Vec<(String, bool, bool)> = pool.install(move || {
            paths_slice
                .par_iter()
                .map_with(db, |worker_db, path| {
                    let loaded = worker_db.load_target_file(path, true).expect("parse");
                    let provider = TyTypeProvider::new(worker_db, loaded.program_file);
                    let tuple = match loaded.parsed().syntax().body.last().expect("last") {
                        ast::Stmt::Assign(a) => match a.value.as_ref() {
                            ast::Expr::Tuple(t) => &t.elts,
                            _ => panic!("expected tuple"),
                        },
                        _ => panic!("expected assign"),
                    };
                    let is_pl = provider
                        .matches_probe(&tuple[0], ProbeId::PolarsLazyFrame)
                        .matched;
                    let is_pd = provider
                        .matches_probe(&tuple[1], ProbeId::PandasDataFrame)
                        .matched;
                    (
                        path.file_name()
                            .expect("name")
                            .to_string_lossy()
                            .into_owned(),
                        is_pl,
                        is_pd,
                    )
                })
                .collect()
        });
        records.sort_by(|a, b| a.0.cmp(&b.0));
        serde_json::to_string(&records).expect("serialize")
    };

    let single = run_with_threads(1);
    let multi = run_with_threads(4);
    assert_eq!(single, multi);
    assert!(single.contains("true,true"));
}

#[test]
fn cross_platform_virtual_stub_root_and_overlay_system() {
    assert_eq!(virtual_stub_root_for(false), "/__xpx_stubs__");
    assert_eq!(virtual_stub_root_for(true), r"C:\__xpx_stubs__");
    assert_eq!(
        format_virtual_stub_path("polars-stubs/lazyframe/frame.pyi", false),
        "/__xpx_stubs__/polars-stubs/lazyframe/frame.pyi"
    );
    assert_eq!(
        format_virtual_stub_path("polars-stubs/lazyframe/frame.pyi", true),
        r"C:\__xpx_stubs__\polars-stubs\lazyframe\frame.pyi"
    );

    let cwd = SystemPathBuf::from_path_buf(std::env::current_dir().expect("cwd")).expect("utf8");
    let os = OsSystem::new(&cwd);
    let enabled = ["polars"].into_iter().collect();
    let vroot = SystemPathBuf::from(virtual_stub_root_for(cfg!(windows)));
    let overlay = OverlaySystem::new(os, vroot.clone(), &enabled, true);

    let pl_init = vroot.join("polars-stubs").join("__init__.pyi");
    assert!(overlay.is_file(&pl_init));
    assert!(overlay.is_directory(&vroot.join("polars-stubs")));
    assert_eq!(overlay.canonicalize_path(&pl_init).expect("canon"), pl_init);
    assert!(overlay.is_same_file(&pl_init, &pl_init).expect("same"));
    assert!(
        overlay
            .read_to_string(&pl_init)
            .expect("read")
            .contains("LazyFrame")
    );
    assert!(!overlay.path_exists(&vroot.join("numpy-stubs")));
    let entries: Vec<String> = overlay
        .read_directory(&vroot)
        .expect("read dir")
        .map(|e| {
            e.expect("entry")
                .path()
                .file_name()
                .expect("name")
                .to_string()
        })
        .collect();
    assert_eq!(entries, vec!["_xpx_probes.pyi", "polars-stubs"]);
    assert!(overlay.path_metadata(&cwd).is_ok());
}

#[test]
fn hermetic_real_module_side_effects_proof() {
    let ws = TempWorkspace::new("hermetic_imports");
    ws.write(
        "pkg/__init__.py",
        "import plotly.io as pio\npio.templates.default = 'simple_white'\n",
    );
    let pkg_chart = ws.write(
        "pkg/chart.py",
        "import plotly.graph_objects as go\nfig = go.Figure()\n",
    );
    ws.write(
        "express_cfg.py",
        "import plotly.express as px\npx.defaults.template = 'simple_white'\n",
    );
    let go_misses_express = ws.write(
        "go_only.py",
        "import plotly.graph_objects as go\nimport express_cfg\nfig = go.Figure()\n",
    );

    let db = offline_db(ws.path());
    let l_pkg = db.load_target_file(&pkg_chart, false).expect("parse");
    assert!(
        collect_imported_side_effects(&db, l_pkg.program_file)
            .plotly_global_template
            .is_definite()
    );
    let l_go = db
        .load_target_file(&go_misses_express, false)
        .expect("parse");
    let go_fx = collect_imported_side_effects(&db, l_go.program_file);
    assert!(go_fx.plotly_express_template.is_definite());
    assert!(!go_fx.plotly_global_template.may_be_set());
}

#[test]
fn hermetic_caller_propagation_dtype_and_state_proofs() {
    let ws = TempWorkspace::new("hermetic_engine");
    let main_py = ws.write(
        "engine_mini.py",
        r"
import numpy as np
import plotly.express as px
import statsmodels.api as sm
from mlforecast import MLForecast
from mlforecast.utils import PredictionIntervals
from numpy.typing import NDArray

class Drawing:
    def update_xaxes(self, **kw): return self

def outer(first):
    return inner(first)

def inner(second):
    return second.update_xaxes(tickangle=-90)

def mixed(fig):
    return fig.update_xaxes(tickangle=-90)

def run_engine(a64: NDArray[np.float64], a32: NDArray[np.float32], train, y, X):
    outer(px.scatter())
    mixed(px.scatter())
    mixed(Drawing())
    res = sm.OLS(y, X).fit('pinv', 'HC3')
    res.compare_f_test(res)
    mf = MLForecast(models=[], freq='D')
    mf.fit(train)
    mf.predict(h=7, level=[95])
    mf.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    mf.predict(h=7, level=[95])
    _ = (a64, a32)
",
    );

    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&main_py, false).expect("parse");
    let provider = TyTypeProvider::new(&db, loaded.program_file);
    let facts = FileFacts::new(&provider, loaded.parsed());
    let module = loaded.parsed().syntax();

    let inner_fn = find_function(module, "inner").expect("inner");
    let inner_call = find_method_calls(&inner_fn.body, "update_xaxes")[0];
    let ast::Expr::Attribute(inner_attr) = inner_call.func.as_ref() else {
        panic!("attr");
    };
    assert!(
        expr_matches_probe_with_caller_propagation(
            &facts,
            Some(inner_fn),
            &inner_attr.value,
            ProbeId::PlotlyFigure,
        )
        .matched
    );

    let mixed_fn = find_function(module, "mixed").expect("mixed");
    let mixed_call = find_method_calls(&mixed_fn.body, "update_xaxes")[0];
    let ast::Expr::Attribute(mixed_attr) = mixed_call.func.as_ref() else {
        panic!("attr");
    };
    assert!(
        !expr_matches_probe_with_caller_propagation(
            &facts,
            Some(mixed_fn),
            &mixed_attr.value,
            ProbeId::PlotlyFigure,
        )
        .matched
    );

    let run_fn = find_function(module, "run_engine").expect("run_engine");
    let a64 = find_name_loads(&run_fn.body, "a64")[0];
    let a32 = find_name_loads(&run_fn.body, "a32")[0];
    assert!(
        provider
            .matches_probe(a64, ProbeId::NumpyNdarrayFloat64)
            .matched
    );
    assert!(
        !provider
            .matches_probe(a32, ProbeId::NumpyNdarrayFloat64)
            .matched
    );
    assert!(
        provider
            .matches_probe(a32, ProbeId::NumpyNdarrayFloat32)
            .matched
    );

    let ftest = find_method_calls(&run_fn.body, "compare_f_test")[0];
    let ast::Expr::Attribute(res_attr) = ftest.func.as_ref() else {
        panic!("attr");
    };
    assert!(
        provider
            .matches_probe(&res_attr.value, ProbeId::StatsmodelsRegressionResults)
            .matched
    );
    let fit_origin = unique_reaching_call(&facts, &res_attr.value).expect("fit origin");
    assert_eq!(fit_origin.arguments.args.len(), 2);

    let preds = find_method_calls(&run_fn.body, "predict");
    assert_eq!(preds.len(), 2);
    assert!(!has_prior_method_call(
        &provider,
        &run_fn.body,
        receiver_of(preds[0]),
        "fit",
        preds[0].range(),
        |c| c.arguments.find_keyword("prediction_intervals").is_some(),
    ));
    assert!(has_prior_method_call(
        &provider,
        &run_fn.body,
        receiver_of(preds[1]),
        "fit",
        preds[1].range(),
        |c| c.arguments.find_keyword("prediction_intervals").is_some(),
    ));
}

#[test]
fn real_venv_numpy_and_polars_parity_when_configured() {
    let Ok(venv_path) = std::env::var("XPX_PHASE0_REAL_VENV") else {
        return;
    };
    let venv = PathBuf::from(venv_path);
    assert!(venv.exists(), "XPX_PHASE0_REAL_VENV must exist");

    let ws = TempWorkspace::new("real_venv_parity");
    let file = ws.write(
        "real_pkg.py",
        r"
from typing import Any
import numpy as np
import polars as pl
from numpy.typing import NDArray

def check(
    a64: NDArray[np.float64],
    a32: NDArray[np.float32],
    a_any: NDArray[Any],
    a_bare: np.ndarray,
    a_floating: NDArray[np.floating],
    a_signed: NDArray[np.signedinteger[Any]],
    s_floating: np.floating[Any],
):
    lf = pl.LazyFrame({'x': [1, 2]})
    df = lf.collect()
    expr = pl.col('x')
    _ = (lf, df, expr, a64, a32, a_any, a_bare, a_floating, a_signed, s_floating)
",
    );

    let db_bundled = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv.clone()),
        project_root: Some(ws.path().to_path_buf()),
        src_roots: vec![ws.path().to_path_buf()],
        enable_bundled_stubs: true,
        ..TyConfig::default()
    })
    .expect("init real venv db with bundled stubs");
    let db_plain = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::Explicit(venv),
        project_root: Some(ws.path().to_path_buf()),
        src_roots: vec![ws.path().to_path_buf()],
        enable_bundled_stubs: false,
        ..TyConfig::default()
    })
    .expect("init real venv db without bundled stubs");

    // Real typed polars & numpy ship py.typed -> bundled stubs MUST NOT mount for them!
    assert!(!db_bundled.mounted_stub_libraries().contains("polars"));
    assert!(!db_bundled.mounted_stub_libraries().contains("numpy"));

    let l1 = db_bundled.load_target_file(&file, false).expect("parse");
    let l2 = db_plain.load_target_file(&file, false).expect("parse");
    let p1 = TyTypeProvider::new(&db_bundled, l1.program_file);
    let p2 = TyTypeProvider::new(&db_plain, l2.program_file);

    let f1 = find_function(l1.parsed().syntax(), "check").expect("check");
    let f2 = find_function(l2.parsed().syntax(), "check").expect("check");
    let elts1 = match f1.body.last().expect("last") {
        ast::Stmt::Assign(a) => match a.value.as_ref() {
            ast::Expr::Tuple(t) => &t.elts,
            _ => panic!("tuple"),
        },
        _ => panic!("assign"),
    };
    let elts2 = match f2.body.last().expect("last") {
        ast::Stmt::Assign(a) => match a.value.as_ref() {
            ast::Expr::Tuple(t) => &t.elts,
            _ => panic!("tuple"),
        },
        _ => panic!("assign"),
    };

    // Exact parity WITH vs WITHOUT bundled stubs across every expression!
    for (idx, probe, expected) in [
        (0, ProbeId::PolarsLazyFrame, true),
        (1, ProbeId::PolarsDataFrame, true),
        (2, ProbeId::PolarsExpr, true),
        (3, ProbeId::NumpyNdarrayFloat64, true),
        (4, ProbeId::NumpyNdarrayFloat32, true),
        (4, ProbeId::NumpyNdarrayFloat64, false),
        (5, ProbeId::NumpyNdarrayFloat64, false),
        (6, ProbeId::NumpyNdarrayFloat64, false),
        (7, ProbeId::NumpyNdarrayFloat32, false),
        (7, ProbeId::NumpyNdarrayFloat64, false),
        (8, ProbeId::NumpyNdarrayInt64, false),
        (9, ProbeId::NumpyFloat32, false),
        (9, ProbeId::NumpyFloat64, false),
    ] {
        let e1 = p1.matches_probe(&elts1[idx], probe);
        let e2 = p2.matches_probe(&elts2[idx], probe);
        assert_eq!(
            e1, e2,
            "bundle vs no-bundle mismatch at idx={idx} {probe:?}"
        );
        assert_eq!(
            e1.matched, expected,
            "real upstream package proof failed at idx={idx} {probe:?}: {e1:?}"
        );
    }
}

#[test]
fn round1_soundness_regressions_aliases_typevars_isinstance_and_dtypes() {
    let ws = TempWorkspace::new("r1_soundness");
    let file = ws.write(
        "soundness.py",
        r"
from typing import Any, TypeVar
import numpy as np
import polars as pl
from numpy.typing import NDArray

type MaybeLazy = pl.LazyFrame | Any
TAny = TypeVar('TAny', bound=Any)

def check(
    alias_val: MaybeLazy,
    tv_val: TAny,
    unknown_val,
    float_any_arr: NDArray[np.float64 | Any],
    floating_arr: NDArray[np.floating],
    signed_arr: NDArray[np.signedinteger],
    floating_scalar: np.floating,
):
    if isinstance(unknown_val, pl.LazyFrame):
        narrowed = unknown_val
    else:
        return
    _ = (alias_val, tv_val, narrowed, float_any_arr, floating_arr, signed_arr, floating_scalar)
",
    );

    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&file, false).expect("parse");
    let provider = TyTypeProvider::new(&db, loaded.program_file);
    let func = find_function(loaded.parsed().syntax(), "check").expect("check");
    let elts = match func.body.last().expect("last") {
        ast::Stmt::Assign(a) => match a.value.as_ref() {
            ast::Expr::Tuple(t) => &t.elts,
            _ => panic!("tuple"),
        },
        _ => panic!("assign"),
    };

    // PEP 695 `type MaybeLazy = pl.LazyFrame | Any` MUST NOT match
    assert!(
        !provider
            .matches_probe(&elts[0], ProbeId::PolarsLazyFrame)
            .matched
    );
    // Unbounded/Any-bound TypeVar MUST NOT match
    assert!(
        !provider
            .matches_probe(&elts[1], ProbeId::PolarsLazyFrame)
            .matched
    );
    // `if isinstance(unknown_val, pl.LazyFrame):` (Unknown & LazyFrame) MUST match!
    assert!(
        provider
            .matches_probe(&elts[2], ProbeId::PolarsLazyFrame)
            .matched
    );
    // Partial dynamic dtype probes MUST NOT match specific concrete dtypes!
    assert!(
        !provider
            .matches_probe(&elts[3], ProbeId::NumpyNdarrayFloat64)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&elts[4], ProbeId::NumpyNdarrayFloat32)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&elts[4], ProbeId::NumpyNdarrayFloat64)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&elts[5], ProbeId::NumpyNdarrayInt64)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&elts[6], ProbeId::NumpyFloat32)
            .matched
    );
    assert!(
        !provider
            .matches_probe(&elts[6], ProbeId::NumpyFloat64)
            .matched
    );
}

#[test]
fn round1_probe_hijack_and_data_dir_stub_mounting_regressions() {
    // 1. Local `polars.py` defining `class LazyFrame` MUST NOT hijack PolarsLazyFrame probe.
    let ws_hijack = TempWorkspace::new("r1_probe_hijack");
    ws_hijack.write("polars.py", "class LazyFrame:\n    pass\n");
    let app = ws_hijack.write(
        "app.py",
        "import polars as pl\nfake = pl.LazyFrame()\n_ = fake\n",
    );
    let db_hijack = offline_db(ws_hijack.path());
    let l_hijack = db_hijack.load_target_file(&app, false).expect("parse");
    let p_hijack = TyTypeProvider::new(&db_hijack, l_hijack.program_file);
    let fake_load = find_name_loads(&l_hijack.parsed().syntax().body, "fake")[0];
    let ev = p_hijack.matches_probe(fake_load, ProbeId::PolarsLazyFrame);
    assert!(
        !ev.matched,
        "local polars.LazyFrame must NOT match probe: {ev:?}"
    );
    assert_eq!(ev.uncertainty, TypeUncertainty::MissingProbe);

    // 2. Data-only `polars/` directory (no __init__.py) MUST NOT disable bundled polars-stubs.
    let ws_data = TempWorkspace::new("r1_data_dir");
    ws_data.write("polars/notes.txt", "not a python package\n");
    let data_app = ws_data.write(
        "use_pl.py",
        "import polars as pl\nlf = pl.LazyFrame()\n_ = lf\n",
    );
    let db_data = offline_db(ws_data.path());
    assert!(db_data.mounted_stub_libraries().contains("polars"));
    let l_data = db_data.load_target_file(&data_app, false).expect("parse");
    let p_data = TyTypeProvider::new(&db_data, l_data.program_file);
    let lf_load = find_name_loads(&l_data.parsed().syntax().body, "lf")[0];
    assert!(
        p_data
            .matches_probe(lf_load, ProbeId::PolarsLazyFrame)
            .matched
    );
}

#[test]
fn round1_provenance_imports_caller_identity_unpack_and_rebinding_regressions() {
    let ws = TempWorkspace::new("r1_prov");
    // 1. `from . import theme`, `import subpkg.mod` (subpkg/__init__.py), `import plotly.io`
    // without alias, `from plotly.io import templates`, and module-level `if` block.
    ws.write(
        "pkg/theme.py",
        "import plotly.io\nif True:\n    plotly.io.templates.default = 'simple_white'\n",
    );
    ws.write("pkg/__init__.py", "");
    let rel_import = ws.write(
        "pkg/consumer.py",
        "from . import theme\nimport plotly.graph_objects as go\n",
    );
    ws.write(
        "ini/__init__.py",
        "from plotly.io import templates\ntemplates.default = 'simple_white'\n",
    );
    ws.write("ini/sub.py", "X = 1\n");
    let subpkg_import = ws.write("use_sub.py", "import ini.sub\n");

    // 2. Caller propagation: method with same name as top-level fn + explicit annotation + unpack + rebind
    let edge_py = ws.write(
        "edges.py",
        r"
import plotly.express as px
import statsmodels.api as sm
from mlforecast import MLForecast
from mlforecast.utils import PredictionIntervals

class Drawing:
    def update_xaxes(self, **kw): return self

def draw(fig):
    return fig.update_xaxes(tickangle=-90)

def annotated_drawing(fig: Drawing):
    return fig.update_xaxes(tickangle=-90)

class Panel:
    def draw(self, fig):
        return fig.update_xaxes(tickangle=-90)

def caller(y, X, train):
    draw(px.scatter())
    annotated_drawing(px.scatter())
    other, res = sm.OLS(y, X).fit('pinv', 'HC3')
    _ = (other, res)
    mf = MLForecast(models=[], freq='D')
    mf.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    mf = MLForecast(models=[], freq='D')
    mf.predict(h=7, level=[95])
",
    );

    let db = offline_db(ws.path());
    let l_rel = db.load_target_file(&rel_import, false).expect("parse");
    assert!(
        collect_imported_side_effects(&db, l_rel.program_file)
            .plotly_global_template
            .is_definite()
    );
    let l_sub = db.load_target_file(&subpkg_import, false).expect("parse");
    assert!(
        collect_imported_side_effects(&db, l_sub.program_file)
            .plotly_global_template
            .is_definite()
    );

    let l_edge = db.load_target_file(&edge_py, false).expect("parse");
    let p_edge = TyTypeProvider::new(&db, l_edge.program_file);
    let facts_edge = FileFacts::new(&p_edge, l_edge.parsed());
    let module = l_edge.parsed().syntax();

    // Explicit `fig: Drawing` annotation MUST NOT be overridden by caller `px.scatter()`!
    let ann_fn = find_function(module, "annotated_drawing").expect("ann");
    let ann_call = find_method_calls(&ann_fn.body, "update_xaxes")[0];
    let ast::Expr::Attribute(ann_attr) = ann_call.func.as_ref() else {
        panic!("attr");
    };
    assert!(
        !expr_matches_probe_with_caller_propagation(
            &facts_edge,
            Some(ann_fn),
            &ann_attr.value,
            ProbeId::PlotlyFigure,
        )
        .matched
    );

    // `Panel.draw(self, fig)` MUST NOT be proven by top-level `draw(px.scatter())`!
    let panel_draw = module
        .body
        .iter()
        .find_map(|s| match s {
            ast::Stmt::ClassDef(cls) if cls.name.as_str() == "Panel" => {
                cls.body.iter().find_map(|cs| match cs {
                    ast::Stmt::FunctionDef(f) if f.name.as_str() == "draw" => Some(f),
                    _ => None,
                })
            }
            _ => None,
        })
        .expect("Panel.draw");
    let panel_call = find_method_calls(&panel_draw.body, "update_xaxes")[0];
    let ast::Expr::Attribute(panel_attr) = panel_call.func.as_ref() else {
        panic!("attr");
    };
    assert!(
        !expr_matches_probe_with_caller_propagation(
            &facts_edge,
            Some(panel_draw),
            &panel_attr.value,
            ProbeId::PlotlyFigure,
        )
        .matched
    );

    // Tuple unpacking `other, res = sm.OLS(...).fit(...)` MUST return None from `unique_reaching_call`!
    let caller_fn = find_function(module, "caller").expect("caller");
    let other_load = find_name_loads(&caller_fn.body, "other")[0];
    assert!(unique_reaching_call(&facts_edge, other_load).is_none());

    // Rebinding `mf = MLForecast(...)` between `fit(..., prediction_intervals=...)` and `predict` resets state!
    let pred = find_method_calls(&caller_fn.body, "predict")[0];
    assert!(!has_prior_method_call(
        &p_edge,
        &caller_fn.body,
        receiver_of(pred),
        "fit",
        pred.range(),
        |c| c.arguments.find_keyword("prediction_intervals").is_some(),
    ));
}

#[test]
fn round1_symlink_fix_safety_post_write_sync_and_venv_python_symlink() {
    let ws = TempWorkspace::new("r1_paths");

    // 1. Post-write sync: after apply_fix_loop_with_db persists an edit, subsequent external disk
    // edits MUST be visible to Salsa (override cleared + file.sync called).
    let synced = ws.write("synced.py", "x = 1\n");
    let mut db = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(ws.path().to_path_buf()),
        src_roots: vec![ws.path().to_path_buf()],
        disable_eviction: false,
        ..TyConfig::default()
    })
    .expect("init db");
    let out = apply_fix_loop_with_db(&mut db, &synced, 3, |_, loaded| {
        (loaded.source.as_str() == "x = 1\n").then(|| "x = 2\n".to_string())
    })
    .expect("fix");
    assert_eq!(
        out,
        FixLoopOutcome::Completed {
            iterations_applied: 1,
            rolled_back: false,
            final_source: "x = 2\n".to_string(),
        }
    );
    fs::write(&synced, "x = 99\n").expect("external write");
    let file = db.open_target_file(&synced).expect("open");
    file.sync(&mut db);
    let reloaded = db.load_target_file(&synced, false).expect("reload");
    assert_eq!(reloaded.source.as_str(), "x = 99\n");

    // 2. Unix symlink + `..` fix safety: read & write MUST target the exact same canonical file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let proj = ws.path().join("proj");
        let other_sub = ws.path().join("other").join("sub");
        fs::create_dir_all(&proj).expect("proj");
        fs::create_dir_all(&other_sub).expect("other_sub");
        let proj_a = proj.join("a.py");
        let other_a = ws.path().join("other").join("a.py");
        fs::write(&proj_a, "v = 'proj'\n").expect("write proj_a");
        fs::write(&other_a, "v = 'other'\n").expect("write other_a");
        symlink(&other_sub, proj.join("link")).expect("symlink");

        let via_link = proj.join("link").join("..").join("a.py");
        let mut sym_db = XpxDb::new(&TyConfig {
            environment: EnvironmentMode::OfflineHermetic,
            project_root: Some(ws.path().to_path_buf()),
            src_roots: vec![ws.path().to_path_buf()],
            disable_eviction: false,
            ..TyConfig::default()
        })
        .expect("init sym_db");
        let res = apply_fix_loop_with_db(&mut sym_db, &via_link, 2, |_, loaded| {
            (loaded.source.as_str() == "v = 'other'\n").then(|| "v = 'other_fixed'\n".to_string())
        })
        .expect("fix via symlink");
        assert!(matches!(
            res,
            FixLoopOutcome::Completed {
                iterations_applied: 1,
                ..
            }
        ));
        // `other/a.py` was both read and updated; `proj/a.py` is completely untouched!
        assert_eq!(
            fs::read_to_string(&other_a).expect("other_a"),
            "v = 'other_fixed'\n"
        );
        assert_eq!(fs::read_to_string(&proj_a).expect("proj_a"), "v = 'proj'\n");

        // 3. Explicit `--python .venv/bin/python` symlink preserves virtual environment!
        let (venv_root, sp_dir) = create_fake_venv(&ws, "sym_venv");
        let bin_dir = venv_root.join("bin");
        fs::create_dir_all(&bin_dir).expect("bin_dir");
        let venv_python = bin_dir.join("python");
        symlink("/usr/bin/python3", &venv_python).expect("symlink python");
        fs::create_dir_all(sp_dir.join("polars-stubs")).expect("polars-stubs");
        fs::write(
            sp_dir.join("polars-stubs").join("__init__.pyi"),
            "class LazyFrame: ...\n",
        )
        .expect("write stub");

        let venv_db = XpxDb::new(&TyConfig {
            environment: EnvironmentMode::Explicit(venv_python),
            project_root: Some(ws.path().to_path_buf()),
            src_roots: vec![ws.path().to_path_buf()],
            ..TyConfig::default()
        })
        .expect("explicit symlinked venv python should resolve venv");
        assert!(
            !venv_db.mounted_stub_libraries().contains("polars"),
            "venv site-packages polars-stubs should be discovered through symlinked bin/python"
        );
    }
}

#[test]
fn round2_stale_cache_fix_missing_parent_and_extra_path_probe_hijack() {
    let ws = TempWorkspace::new("r2_safety");

    // 1. Check -> external disk edit -> apply_fix_loop_with_db MUST sync first and preserve
    // the external edit rather than overwriting it with stale Salsa-cached source!
    let target = ws.write("edited.py", "x = 1\n");
    let mut db = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(ws.path().to_path_buf()),
        src_roots: vec![ws.path().to_path_buf()],
        disable_eviction: false,
        ..TyConfig::default()
    })
    .expect("init db");
    let initial = db.load_target_file(&target, false).expect("initial check");
    assert_eq!(initial.source.as_str(), "x = 1\n");
    drop(initial);

    // External user edit lands on disk after the initial check phase.
    fs::write(&target, "x = 1\nUSER_EDIT = True\n").expect("external edit");
    let outcome = apply_fix_loop_with_db(&mut db, &target, 3, |_, loaded| {
        loaded
            .source
            .as_str()
            .contains("x = 1")
            .then(|| loaded.source.as_str().replace("x = 1", "x = 2"))
    })
    .expect("fix loop");
    assert!(matches!(
        outcome,
        FixLoopOutcome::Completed {
            iterations_applied: 1,
            ..
        }
    ));
    let on_disk = fs::read_to_string(&target).expect("read");
    assert_eq!(
        on_disk, "x = 2\nUSER_EDIT = True\n",
        "external user edit must be preserved"
    );

    // 2. Nonexistent parent + `..` MUST fail closed (never lexically redirect to `edited.py`).
    let bogus = ws.path().join("missing_dir").join("..").join("edited.py");
    assert!(matches!(
        db.load_target_file(&bogus, false),
        Err(TargetLoadError::Io(_))
    ));
    assert!(
        apply_fix_loop_with_db(&mut db, &bogus, 2, |_, _| Some("clobbered = 1\n".into())).is_err()
    );
    assert_eq!(
        fs::read_to_string(&target).expect("read"),
        "x = 2\nUSER_EDIT = True\n"
    );

    // 3. Local `polars.py` re-exporting `LazyFrame = int` AND `extra_paths/polars.py` runtime
    // module MUST both be rejected as probe sources (`MissingProbe`).
    let ws_reexport = TempWorkspace::new("r2_reexport");
    ws_reexport.write("polars.py", "LazyFrame = int\n");
    let app_re = ws_reexport.write(
        "app.py",
        "import polars as pl\nx = pl.LazyFrame(1)\n_ = x\n",
    );
    let db_re = offline_db(ws_reexport.path());
    let l_re = db_re.load_target_file(&app_re, false).expect("parse");
    let p_re = TyTypeProvider::new(&db_re, l_re.program_file);
    let x_re = find_name_loads(&l_re.parsed().syntax().body, "x")[0];
    assert_eq!(
        p_re.matches_probe(x_re, ProbeId::PolarsLazyFrame)
            .uncertainty,
        TypeUncertainty::MissingProbe
    );

    let ws_extra = TempWorkspace::new("r2_extra_py");
    let extra_dir = ws_extra.path().join("extra");
    fs::create_dir_all(&extra_dir).expect("extra");
    fs::write(extra_dir.join("polars.py"), "class LazyFrame: pass\n").expect("write extra polars");
    let app_ex = ws_extra.write(
        "app.py",
        "import polars as pl\nlf = pl.LazyFrame()\n_ = lf\n",
    );
    let db_ex = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(ws_extra.path().to_path_buf()),
        src_roots: vec![ws_extra.path().to_path_buf()],
        extra_paths: vec![extra_dir],
        ..TyConfig::default()
    })
    .expect("db_ex");
    let l_ex = db_ex.load_target_file(&app_ex, false).expect("parse");
    let p_ex = TyTypeProvider::new(&db_ex, l_ex.program_file);
    let lf_ex = find_name_loads(&l_ex.parsed().syntax().body, "lf")[0];
    let ex_ev = p_ex.matches_probe(lf_ex, ProbeId::PolarsLazyFrame);
    assert!(!ex_ev.matched);
    assert_eq!(ex_ev.uncertainty, TypeUncertainty::MissingProbe);

    // Legitimate stub directory inside `extra_paths` (`extra_stubs/polars-stubs/__init__.pyi`) IS accepted!
    let ws_ex_stub = TempWorkspace::new("r2_extra_stub");
    let extra_stub_dir = ws_ex_stub.path().join("extra_stubs");
    fs::create_dir_all(extra_stub_dir.join("polars-stubs")).expect("extra_stubs");
    fs::write(
        extra_stub_dir.join("polars-stubs").join("__init__.pyi"),
        "class LazyFrame:\n    def extra_stub_method(self) -> int: ...\n",
    )
    .expect("write extra stub");
    let app_es = ws_ex_stub.write(
        "app.py",
        "import polars as pl\nlf = pl.LazyFrame()\n_ = lf\n",
    );
    let db_es = XpxDb::new(&TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(ws_ex_stub.path().to_path_buf()),
        src_roots: vec![ws_ex_stub.path().to_path_buf()],
        extra_paths: vec![extra_stub_dir],
        ..TyConfig::default()
    })
    .expect("db_es");
    let l_es = db_es.load_target_file(&app_es, false).expect("parse");
    let p_es = TyTypeProvider::new(&db_es, l_es.program_file);
    let lf_es = find_name_loads(&l_es.parsed().syntax().body, "lf")[0];
    assert!(p_es.matches_probe(lf_es, ProbeId::PolarsLazyFrame).matched);
}

#[test]
fn round2_ambiguous_caller_and_compound_rebinding_regressions() {
    let ws = TempWorkspace::new("r2_prov");
    let file = ws.write(
        "ambig.py",
        r"
import plotly.express as px
from mlforecast import MLForecast
from mlforecast.utils import PredictionIntervals

class Drawing:
    def update_xaxes(self, **kw): return self

def tilt(fig):
    return fig.update_xaxes(tickangle=-90)

def calls(cond: bool):
    tilt(px.scatter())
    if cond:
        global tilt
        tilt = None
    tilt(Drawing())

def state_cases(cond: bool, train, items):
    mf1 = MLForecast(models=[], freq='D')
    mf1.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    if cond:
        mf1 = MLForecast(models=[], freq='D')
    mf1.predict(h=7, level=[95])

    mf2 = MLForecast(models=[], freq='D')
    mf2.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    if cond:
        mf2.fit(train)
    mf2.predict(h=7, level=[95])

    mf3 = MLForecast(models=[], freq='D')
    mf3.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    for mf3 in items:
        pass
    mf3.predict(h=7, level=[95])
",
    );

    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&file, false).expect("parse");
    let provider = TyTypeProvider::new(&db, loaded.program_file);
    let facts = FileFacts::new(&provider, loaded.parsed());
    let module = loaded.parsed().syntax();

    // Ambiguous conditional `global tilt` rebinding MUST fail caller propagation!
    let tilt_fn = find_function(module, "tilt").expect("tilt");
    let tilt_call = find_method_calls(&tilt_fn.body, "update_xaxes")[0];
    let ast::Expr::Attribute(tilt_attr) = tilt_call.func.as_ref() else {
        panic!("attr");
    };
    assert!(
        !expr_matches_probe_with_caller_propagation(
            &facts,
            Some(tilt_fn),
            &tilt_attr.value,
            ProbeId::PlotlyFigure,
        )
        .matched
    );

    // Compound-statement rebinding / conditional refit / loop target all reset `has_prior_method_call`!
    let state_fn = find_function(module, "state_cases").expect("state_cases");
    let preds = find_method_calls(&state_fn.body, "predict");
    assert_eq!(preds.len(), 3);
    for (idx, var_name) in ["mf1", "mf2", "mf3"].into_iter().enumerate() {
        assert!(
            !has_prior_method_call(
                &provider,
                &state_fn.body,
                receiver_of(preds[idx]),
                "fit",
                preds[idx].range(),
                |c| c.arguments.find_keyword("prediction_intervals").is_some(),
            ),
            "{var_name} compound rebind/refit must invalidate prior fit"
        );
    }
}

#[test]
fn round3_shared_alias_dag_depth_22_terminates_without_exponential_blowup() {
    use std::fmt::Write;
    let ws = TempWorkspace::new("r3_alias_dag");
    let mut src = String::from("import polars as pl\ntype T0 = pl.LazyFrame\n");
    for i in 1..=22 {
        let prev = i - 1;
        let _ = writeln!(src, "type L{i} = T{prev}");
        let _ = writeln!(src, "type R{i} = T{prev}");
        let _ = writeln!(src, "type T{i} = L{i} | R{i}");
    }
    src.push_str("def f(x: T22):\n    _ = x\n");
    let file = ws.write("alias_dag.py", &src);

    let db = offline_db(ws.path());
    let loaded = db.load_target_file(&file, false).expect("parse");
    let provider = TyTypeProvider::new(&db, loaded.program_file);
    let f = find_function(loaded.parsed().syntax(), "f").expect("f");
    let x_load = find_name_loads(&f.body, "x")[0];

    let started = std::time::Instant::now();
    let ev = provider.matches_probe(x_load, ProbeId::PolarsLazyFrame);
    let (fqns, _) = provider.nominal_fqns(x_load);
    let elapsed = started.elapsed();

    assert!(
        elapsed.as_secs() < 5,
        "depth-22 alias DAG took too long ({elapsed:?}), memoization/budget failed"
    );
    assert!(
        ev.matched,
        "homogeneous LazyFrame alias DAG should match: {ev:?}"
    );
    assert!(
        fqns.iter()
            .any(|f| f.matches("polars.lazyframe.frame", "LazyFrame"))
    );

    // Repeated dynamic/non-concrete alias DAG MUST preserve `TypeUncertainty::Dynamic`
    // (memoized uncertainty must not flip repeated non-concrete members to concrete).
    let dyn_file = ws.write(
        "dyn_dag.py",
        r"
from typing import Any
type D = Any | type[int]
type A = D | D
type B = D | D
type T = A | B
def g(y: T):
    _ = y
",
    );
    let db2 = offline_db(ws.path());
    let l2 = db2.load_target_file(&dyn_file, false).expect("parse");
    let p2 = TyTypeProvider::new(&db2, l2.program_file);
    let g = find_function(l2.parsed().syntax(), "g").expect("g");
    let y_load = find_name_loads(&g.body, "y")[0];
    let (dyn_fqns, dyn_unc) = p2.nominal_fqns(y_load);
    assert_eq!(dyn_fqns, Vec::new());
    assert_eq!(dyn_unc, TypeUncertainty::Dynamic);
}

#[test]
fn round4_atomic_fix_write_and_rebinding_regressions() {
    // 1. Atomic write preserves permissions and leaves original file untouched on failure.
    let ws = TempWorkspace::new("r4_atomic");
    let target = ws.write("fixme.py", "x = 1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).expect("chmod");
    }
    let mut db = offline_db(ws.path());
    let out = apply_fix_loop_with_db(&mut db, &target, 2, |_, loaded| {
        if loaded.source.as_str().contains("x = 1") {
            Some("x = 2\n".to_string())
        } else {
            None
        }
    })
    .expect("atomic fix");
    assert!(matches!(
        out,
        FixLoopOutcome::Completed {
            iterations_applied: 1,
            ..
        }
    ));
    assert_eq!(fs::read_to_string(&target).expect("read"), "x = 2\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&target).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "atomic write must preserve file permissions");

        // Make parent directory read-only so creating the same-directory temp file fails
        // (skipped when running as root where mode 0o555 still permits directory writes).
        fs::set_permissions(ws.path(), fs::Permissions::from_mode(0o555)).expect("chmod ro");
        let probe = ws.path().join(".root-probe");
        let dir_is_enforced_ro = fs::write(&probe, "").is_err();
        let _ = fs::remove_file(&probe);
        if dir_is_enforced_ro {
            let err =
                apply_fix_loop_with_db(&mut db, &target, 2, |_, _| Some("x = 3\n".to_string()));
            fs::set_permissions(ws.path(), fs::Permissions::from_mode(0o755)).expect("chmod rw");
            assert!(err.is_err(), "write in read-only directory must fail");
            assert_eq!(
                fs::read_to_string(&target).expect("intact"),
                "x = 2\n",
                "failed atomic write must not truncate or alter original file"
            );
            let stray_tmps: Vec<_> = fs::read_dir(ws.path())
                .expect("read_dir")
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().starts_with(".xpx-fix-tmp-"))
                .collect();
            assert_eq!(stray_tmps.len(), 0, "no temp files may remain");
        } else {
            fs::set_permissions(ws.path(), fs::Permissions::from_mode(0o755)).expect("chmod rw");
        }

        // Read-only target file MUST be refused even in a writable directory.
        fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).expect("chmod 0444");
        let ro_err =
            apply_fix_loop_with_db(&mut db, &target, 2, |_, _| Some("x = 4\n".to_string()));
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).expect("chmod 0644");
        assert!(ro_err.is_err(), "atomic write must refuse read-only target");
        assert_eq!(fs::read_to_string(&target).expect("ro intact"), "x = 2\n");
    }
}

/// Extended rebinding, pattern-capture, exception-handler, and nested-refit invalidations.
#[test]
fn round4_rebinding_and_refit_regressions() {
    let ws = TempWorkspace::new("round4_rebind");
    let rebind_file = ws.write(
        "rebind.py",
        r"
from mlforecast import MLForecast
from mlforecast.utils import PredictionIntervals

def cases(train, other):
    m1 = MLForecast(models=[], freq='D')
    m1.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    def m1(): pass
    m1.predict(h=7, level=[95])

    m2 = MLForecast(models=[], freq='D')
    m2.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    m2 += other
    m2.predict(h=7, level=[95])

    m3 = MLForecast(models=[], freq='D')
    m3.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    print(m3 := other)
    m3.predict(h=7, level=[95])

    m4 = MLForecast(models=[], freq='D')
    m4.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    match other:
        case m4:
            pass
    m4.predict(h=7, level=[95])

    m5 = MLForecast(models=[], freq='D')
    m5.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    try:
        pass
    except Exception as m5:
        pass
    m5.predict(h=7, level=[95])

    m6 = MLForecast(models=[], freq='D')
    m6.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    print(m6.fit(train))
    m6.predict(h=7, level=[95])

    m7 = MLForecast(models=[], freq='D')
    m7.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    r: object = m7.fit(train)
    m7.predict(h=7, level=[95])
",
    );
    let db_rb = offline_db(ws.path());
    let l_rb = db_rb.load_target_file(&rebind_file, false).expect("parse");
    let p_rb = TyTypeProvider::new(&db_rb, l_rb.program_file);
    let cases_fn = find_function(l_rb.parsed().syntax(), "cases").expect("cases");
    let preds = find_method_calls(&cases_fn.body, "predict");
    assert_eq!(preds.len(), 7);
    for (idx, var_name) in ["m1", "m2", "m3", "m4", "m5", "m6", "m7"]
        .into_iter()
        .enumerate()
    {
        // Python deletes `m5` when the handler ends, so the fitted model is the only object that can
        // reach `m5.predict`. Every other case can predict with something else.
        let sees_fitted_model = var_name == "m5";
        assert_eq!(
            has_prior_method_call(
                &p_rb,
                &cases_fn.body,
                receiver_of(preds[idx]),
                "fit",
                preds[idx].range(),
                |c| c.arguments.find_keyword("prediction_intervals").is_some()
            ),
            sees_fitted_model,
            "{var_name} rebinding/capture/refit must invalidate prior fit"
        );
    }
}

#[test]
fn relative_symbol_import_walk_status_completeness() {
    let ws_rel = TempWorkspace::new("r5_rel_status");
    ws_rel.write("pkg/__init__.py", "PKG_CONST = 1\n");
    ws_rel.write("pkg/settings.py", "FLAG = True\n");
    let ok_rel = ws_rel.write(
        "pkg/ok.py",
        "from .settings import FLAG\nfrom . import PKG_CONST\n_ = (FLAG, PKG_CONST)\n",
    );
    let bad_rel = ws_rel.write("pkg/bad.py", "from .missing_mod import x\n_ = x\n");
    let db_rel = offline_db(ws_rel.path());
    let l_ok = db_rel.load_target_file(&ok_rel, false).expect("ok");
    let eff_ok = collect_imported_side_effects(&db_rel, l_ok.program_file);
    assert_eq!(eff_ok.status, xpx::types::ImportWalkStatus::Complete);
    let l_bad = db_rel.load_target_file(&bad_rel, false).expect("bad");
    let eff_bad = collect_imported_side_effects(&db_rel, l_bad.program_file);
    assert_eq!(eff_bad.status, xpx::types::ImportWalkStatus::Incomplete);
}
