use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr};
use xpx::checker::Checker;
use xpx::registry::RuleSet;
use xpx::types::{
    EnvironmentMode, ProbeId, TyConfig, TyTypeProvider, TypeProvider, XpxDb, apply_fix_loop_with_db,
};

const INACTIVE_PYTHON: &str = r#"
import math
from dataclasses import dataclass

@dataclass
class Point:
    x: float
    y: float

    def distance(self, other: "Point") -> float:
        return math.hypot(self.x - other.x, self.y - other.y)

def compute_grid(n: int) -> list[float]:
    origin = Point(0.0, 0.0)
    return [origin.distance(Point(float(i), float(i * 2))) for i in range(n)]
"#;

const POLARS_SAMPLE: &str = r#"
import polars as pl

def run() -> None:
    lf = pl.LazyFrame({"x": [1, 2], "y": [3, 4]})
    for _ in range(3):
        lf.collect()
"#;

fn repeated(snippet: &str, copies: usize) -> String {
    let mut out = String::with_capacity(snippet.len() * copies);
    for _ in 0..copies {
        out.push_str(snippet);
        out.push('\n');
    }
    out
}

struct TempCorpus {
    dir: PathBuf,
    files: Vec<PathBuf>,
    total_bytes: u64,
}

impl TempCorpus {
    fn create(name: &str, count: usize, content: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("xpx_phase0_bench_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create bench corpus dir");
        let mut files = Vec::with_capacity(count);
        for i in 0..count {
            let path = dir.join(format!("mod_{i:04}.py"));
            fs::write(&path, content).expect("write bench file");
            files.push(path);
        }
        Self {
            dir,
            files,
            total_bytes: (content.len() * count) as u64,
        }
    }
}

impl Drop for TempCorpus {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Simulates the syntactic pre-filter for `python/float-around-number` & `same-type-conversion`
/// on `INACTIVE_PYTHON` (which contains `float(i)` calls without numeric library imports):
/// constructs `TyTypeProvider` lazily without initializing `SemanticModel`.
fn check_with_lazy_typed_dispatch(db: &XpxDb, path: &Path, rule_set: &RuleSet) -> usize {
    let loaded = db
        .load_target_file(path, true)
        .expect("bench file must parse cleanly");
    let parsed = loaded.parsed();
    let diagnostics = Checker::check_module(
        parsed.syntax(),
        parsed.tokens(db),
        loaded.source.as_str(),
        path,
        rule_set,
    );
    let provider = TyTypeProvider::new(db, loaded.program_file);
    let has_numeric_import = parsed.syntax().body.iter().any(|stmt| match stmt {
        ast::Stmt::Import(imp) => imp
            .names
            .iter()
            .any(|a| matches!(a.name.as_str(), "numpy" | "pandas" | "polars")),
        ast::Stmt::ImportFrom(imp) => imp
            .module
            .as_deref()
            .is_some_and(|m| matches!(m, "numpy" | "pandas" | "polars")),
        _ => false,
    });
    if has_numeric_import {
        let mut finder = FirstCallFinder(None);
        for stmt in &parsed.syntax().body {
            finder.visit_stmt(stmt);
        }
        if let Some(call_expr) = finder.0 {
            let _ = black_box(provider.matches_probe(call_expr, ProbeId::PolarsLazyFrame));
        }
    }
    diagnostics.len()
}

struct FirstCallFinder<'ast>(Option<&'ast ast::Expr>);

impl<'ast> Visitor<'ast> for FirstCallFinder<'ast> {
    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        if self.0.is_some() {
            return;
        }
        if matches!(expr, ast::Expr::Call(_)) {
            self.0 = Some(expr);
            return;
        }
        walk_expr(self, expr);
    }
}

fn offline_config(root: &Path, disable_eviction: bool) -> TyConfig {
    TyConfig {
        environment: EnvironmentMode::OfflineHermetic,
        project_root: Some(root.to_path_buf()),
        src_roots: vec![root.to_path_buf()],
        disable_eviction,
        ..TyConfig::default()
    }
}

fn count_polars_loop_collect_matches(
    db: &XpxDb,
    loaded: &xpx::types::LoadedTargetFile<'_>,
) -> usize {
    let provider = TyTypeProvider::new(db, loaded.program_file);
    let mut count = 0usize;
    for stmt in &loaded.parsed().syntax().body {
        let ast::Stmt::FunctionDef(func) = stmt else {
            continue;
        };
        for inner in &func.body {
            if let ast::Stmt::For(for_stmt) = inner
                && let Some(ast::Stmt::Expr(es)) = for_stmt.body.first()
                && let ast::Expr::Call(call) = es.value.as_ref()
                && let ast::Expr::Attribute(attr) = call.func.as_ref()
                && provider
                    .matches_probe(&attr.value, ProbeId::PolarsLazyFrame)
                    .matched
            {
                count += 1;
            }
        }
    }
    count
}

fn bench_fresh_files(c: &mut Criterion) {
    let all_rule_set = RuleSet::default();
    let inactive_src = repeated(INACTIVE_PYTHON, 40);
    let corpus = TempCorpus::create("fresh_inactive", 64, &inactive_src);
    let pure_opts = xpx::CheckOptions {
        rule_set: all_rule_set.clone(),
        ..xpx::CheckOptions::default()
    };

    let mut fresh_group = c.benchmark_group("phase0_fresh_files");
    fresh_group.sample_size(20);
    fresh_group.throughput(Throughput::Bytes(corpus.total_bytes));

    fresh_group.bench_function("v011_pure_fast_path_64_files", |b| {
        b.iter(|| {
            let mut count = 0usize;
            for path in &corpus.files {
                let res = xpx::check_file(black_box(path), &pure_opts);
                count += res.diagnostics.len();
            }
            black_box(count)
        });
    });

    fresh_group.bench_function("ruff_db_default_all_lazy_64_files", |b| {
        let cfg = offline_config(&corpus.dir, true);
        b.iter_batched(
            || XpxDb::new(&cfg).expect("init XpxDb"),
            |db| {
                let mut count = 0usize;
                for path in &corpus.files {
                    count += check_with_lazy_typed_dispatch(&db, black_box(path), &all_rule_set);
                }
                black_box(count)
            },
            BatchSize::PerIteration,
        );
    });

    fresh_group.bench_function("ruff_db_e2e_with_db_init_64_files", |b| {
        let cfg = offline_config(&corpus.dir, true);
        b.iter(|| {
            let db = XpxDb::new(&cfg).expect("init XpxDb");
            let mut count = 0usize;
            for path in &corpus.files {
                count += check_with_lazy_typed_dispatch(&db, black_box(path), &all_rule_set);
            }
            black_box(count)
        });
    });

    fresh_group.finish();
}

fn bench_typed_latency(c: &mut Criterion) {
    let typed_corpus = TempCorpus::create("typed_polars", 1, POLARS_SAMPLE);
    let polars_path = typed_corpus.files[0].clone();
    let mut typed_group = c.benchmark_group("phase0_typed_latency");
    typed_group.sample_size(20);

    typed_group.bench_function("cold_single_file_polars_probe", |b| {
        let cfg = offline_config(&typed_corpus.dir, true);
        b.iter(|| {
            let db = XpxDb::new(&cfg).expect("init XpxDb");
            let loaded = db.load_target_file(&polars_path, false).expect("parse");
            let count = count_polars_loop_collect_matches(&db, &loaded);
            assert_eq!(count, 1);
            black_box(count)
        });
    });

    typed_group.bench_function("warm_cached_polars_probe", |b| {
        let cfg = offline_config(&typed_corpus.dir, true);
        let db = XpxDb::new(&cfg).expect("init XpxDb");
        let loaded = db.load_target_file(&polars_path, false).expect("parse");
        b.iter(|| {
            let count = count_polars_loop_collect_matches(&db, &loaded);
            assert_eq!(count, 1);
            black_box(count)
        });
    });

    typed_group.bench_function("serial_typed_fix_override_roundtrip", |b| {
        let cfg = offline_config(&typed_corpus.dir, false);
        b.iter_batched(
            || {
                fs::write(&polars_path, POLARS_SAMPLE).expect("reset sample");
                XpxDb::new(&cfg).expect("init XpxDb")
            },
            |mut db| {
                let outcome = apply_fix_loop_with_db(&mut db, &polars_path, 4, |db, loaded| {
                    let src = loaded.source.as_str();
                    if src.contains("lf.collect()")
                        && count_polars_loop_collect_matches(db, loaded) == 1
                    {
                        return Some(src.replace("lf.collect()", "pass"));
                    }
                    None
                })
                .expect("fix loop");
                assert!(matches!(
                    outcome,
                    xpx::types::FixLoopOutcome::Completed {
                        iterations_applied: 1,
                        rolled_back: false,
                        ..
                    }
                ));
                black_box(outcome)
            },
            BatchSize::PerIteration,
        );
    });

    typed_group.finish();
}

criterion_group!(benches, bench_fresh_files, bench_typed_latency);
criterion_main!(benches);
