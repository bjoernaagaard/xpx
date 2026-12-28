use std::fmt::Write;
use std::hint::black_box;
use std::path::Path;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use ruff_python_parser::parse_module;
use xpx::registry::RuleSet;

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

const ACTIVE_PYTHON: &str = r#"
import pandas as pd
from arch import arch_model

def run_pipeline(returns: pd.Series, df: pd.DataFrame):
    am = arch_model(returns)
    res = am.fit(disp="off")
    f1 = res.forecast(horizon=5, reindex=False)
    f2 = am.forecast(res.params, horizon=3, reindex=False)
    expanded = df["pair"].apply(pd.Series)
    expanded_lambda = df["pair"].apply(lambda v: pd.Series(v))
    return f1, f2, expanded, expanded_lambda
"#;

fn repeated(snippet: &str, copies: usize) -> String {
    let mut out = String::with_capacity(snippet.len() * copies);
    for _ in 0..copies {
        out.push_str(snippet);
        out.push('\n');
    }
    out
}

fn bench_analyzer(c: &mut Criterion) {
    let all_rule_set = RuleSet::default();
    let library_only_rule_set =
        RuleSet::from_selectors(&[], &["python".to_string()]).expect("valid python ignore");
    let inactive_src = repeated(INACTIVE_PYTHON, 40);
    let active_src = repeated(ACTIVE_PYTHON, 40);

    let mut group = c.benchmark_group("analyzer");

    group.throughput(Throughput::Bytes(active_src.len() as u64));
    group.bench_function("parse_only", |b| {
        b.iter(|| parse_module(black_box(&active_src)).expect("valid python"));
    });

    group.throughput(Throughput::Bytes(inactive_src.len() as u64));
    group.bench_function("check_inactive_library_packs", |b| {
        let path = Path::new("inactive.py");
        b.iter(|| xpx::check_source(black_box(&inactive_src), path, &library_only_rule_set));
    });

    group.throughput(Throughput::Bytes(inactive_src.len() as u64));
    group.bench_function("check_default_all_packs", |b| {
        let path = Path::new("inactive.py");
        b.iter(|| xpx::check_source(black_box(&inactive_src), path, &all_rule_set));
    });

    group.throughput(Throughput::Bytes(active_src.len() as u64));
    group.bench_function("check_active_packs", |b| {
        let path = Path::new("active.py");
        b.iter(|| xpx::check_source(black_box(&active_src), path, &all_rule_set));
    });

    let repeated_block = RuleSet::from_selectors(&["python/repeated-block".to_owned()], &[])
        .expect("valid repeated-block selector");
    let mut separators = String::from("def copy(source, sink):\n");
    for i in 0..300 {
        let key = "_".repeat(40 + i);
        writeln!(
            separators,
            "    value = source['{key}']\n    sink['{key}'] = value"
        )
        .expect("writing to a String cannot fail");
    }
    group.throughput(Throughput::Bytes(separators.len() as u64));
    group.bench_function("repeated_block_separator_only", |b| {
        let path = Path::new("separators.py");
        b.iter(|| xpx::check_source(black_box(&separators), path, &repeated_block));
    });

    group.finish();
}

criterion_group!(benches, bench_analyzer);
criterion_main!(benches);
