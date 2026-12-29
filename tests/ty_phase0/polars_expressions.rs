use std::path::Path;

use ruff_diagnostics::Applicability;
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::RuleSet;
use xpx::types::{TypeUncertainty, check_fixture_hermetic, check_source_hermetic};

const RULES: &[&str] = &[
    "polars/deprecated-in-polars",
    "polars/polars-builtin-on-expr-or-series",
    "polars/polars-expr-boolean-op",
    "polars/polars-expr-mask-precedence",
    "polars/polars-list-get-oob",
    "polars/polars-map-elements-native",
    "polars/polars-map-without-return-dtype",
    "polars/polars-mixed-dtype-arithmetic",
    "polars/polars-null-comparison",
    "polars/polars-removed-cast",
    "polars/polars-removed-parameter",
    "polars/polars-selector-coercion",
    "polars/polars-sequential-with-columns",
];
const CURRENT: &str = "[library-versions]\npolars='>=2.1'";

fn rules() -> RuleSet {
    RuleSet::from_selectors(
        &RULES.iter().map(|&s| s.to_owned()).collect::<Vec<_>>(),
        &[],
    )
    .unwrap()
}

fn check(source: &str, config: &str) -> Vec<Diagnostic> {
    let config = Config::parse_xpx_toml(config, Path::new("."), None).unwrap();
    let result = check_source_hermetic(source, Path::new("example.py"), &rules(), &config);
    assert!(
        result.syntax_error.is_none() && result.io_error.is_none(),
        "{result:?}"
    );
    for diagnostic in &result.diagnostics {
        assert!(diagnostic.rule.requires_types());
        assert!(!diagnostic.evidence.is_empty());
        for proof in &diagnostic.evidence {
            assert_ne!(&source[proof.range], "");
            let Fact::Type(ty) = &proof.fact else {
                panic!("missing type proof")
            };
            assert!(
                ty.matched
                    && ty.uncertainty == TypeUncertainty::None
                    && ty.display_summary.is_some(),
                "{ty:?}"
            );
        }
    }
    result.diagnostics
}

fn lines(diagnostics: &[Diagnostic]) -> Vec<usize> {
    diagnostics.iter().map(|d| d.location.line.get()).collect()
}

#[test]
fn parameter_renames_collisions_and_boolean_mappings() {
    let source = r#"import polars as pl
from polars import scan_csv as load
df = pl.DataFrame()
lf = df.lazy()
load("f", dtypes={})
pl.read_csv("f", dtypes={}, schema_overrides={})
pl.scan_csv("f", missing_utf8_is_empty_string=True)
load("f", missing_utf8_is_empty_string=False)
pl.read_csv("f", missing_utf8_is_empty_string=flag)
pl.read_parquet("f", allow_missing_columns=True)
pl.scan_parquet("f", allow_missing_columns=False)
pl.scan_parquet("f", allow_missing_columns=True, missing_columns="raise")
pl.read_ipc_stream("f", rechunk=True)
pl.scan_ndjson("f", rechunk=False)
pl.scan_ipc("f", rechunk=True)
lf.join(lf, join_nulls=True)
df.join(df, join_nulls=False, nulls_equal=True)
df.pivot(columns="x")
df.pivot(columns="x", on="y")
df.top_k(1, descending=True)
lf.bottom_k(1, descending=True, reverse=False)
df.upsample(by="id")
lf.group_by_dynamic(by="id", group_by="key")
lf.collect_async(streaming=True)
pl.collect_all_async([lf], streaming=False)
lf.show_graph(streaming=True, engine="in-memory")
lf.explain(tree_format=True)
lf.explain(tree_format=False)
lf.explain(tree_format=flag)
lf.sink_ipc("f", retries=3)
df.write_csv("f", retries=3)
pl.Categorical(ordering="lexical")
pl.Categorical(ordering="physical")
pl.Categorical(ordering="lexical", # keep
)
pl.Array(pl.Int32, width=3)
pl.Array(pl.Int32, width=3, shape=4)
pl.corr("x", "y", ddof=0)
pl.corr("x", "y", ddof=1, # keep
)
df.glimpse(return_as_string=True)
df.glimpse(return_as_string=False)
df.glimpse(return_as_string=flag)
df.write_ipc_stream("f", future=True)
df.to_arrow(future=False)
df.write_ipc("f", future=True, compat_level=level)
lf.explain(slice_pushdown=False)
pl.collect_all([lf], no_optimization=True)
lf.collect(no_optimization=False)
pl.Series([1]).shift(None)
"#;
    let diagnostics = check(source, CURRENT);
    assert_eq!(
        lines(&diagnostics),
        (5..=50)
            .filter(|i| !matches!(i, 35 | 40))
            .collect::<Vec<_>>()
    );
    assert!(
        diagnostics
            .iter()
            .all(|d| d.rule.name == "polars-removed-parameter")
    );
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 1);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 34, "{fixed}");
    assert_eq!(fixed.matches("# keep").count(), 2);
    for expected in [
        "load(\"f\", schema_overrides={})",
        "empty_string_is_null=False",
        "empty_string_is_null=True",
        "missing_columns=\"insert\"",
        "pl.scan_parquet(\"f\", missing_columns=\"raise\")",
        "pl.read_ipc_stream(\"f\").rechunk()",
        "pl.scan_ndjson(\"f\")",
        "pl.scan_ipc(\"f\")",
        "df.join(df, nulls_equal=True)",
        "df.pivot(on=\"y\")",
        "lf.bottom_k(1, reverse=False)",
        "group_by_dynamic(group_by=\"key\")",
        "collect_async(engine=\"streaming\")",
        "collect_all_async([lf], engine=\"in-memory\")",
        "explain(format=\"tree\")",
        "explain(format=\"plain\")",
        "pl.Array(pl.Int32, shape=4)",
        "return_type=\"string\"",
        "df.glimpse(return_type=None)",
        "compat_level=pl.CompatLevel.newest()",
        "compat_level=pl.CompatLevel.oldest()",
        "optimizations=pl.QueryOptFlags(slice_pushdown=False)",
        "optimizations=pl.QueryOptFlags.none()",
    ] {
        assert!(fixed.contains(expected), "{expected} missing: {fixed}");
    }
    assert!(check(&fixed, CURRENT).iter().all(|d| d.fix.is_none()));
}

#[test]
fn multiple_optimization_flags_and_compatibility_branches() {
    let source = r#"import polars as pl
lf = pl.LazyFrame()
lf.collect(predicate_pushdown=False, streaming=True, simplify_expression=False)
lf.show_graph(_check_order=False)
lf.collect_async(type_coercion=True)
pl.collect_all_async([lf], predicate_pushdown=False)
if hasattr(pl, "foo"):
    lf.collect(streaming=True)
elif pl.__version__ < "2":
    lf.collect(streaming=False)
try:
    pl.read_csv("x", dtypes={})
except (AttributeError, TypeError):
    pass
"#;
    let diagnostics = check(source, CURRENT);
    assert_eq!(lines(&diagnostics), [3, 3, 3, 4]);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("engine=\"streaming\""));
}

#[test]
fn literal_casts_and_mixed_arithmetic_require_known_source_types() {
    let source = r#"import polars as pl
from polars import Date as Day
pl.Series(["a"]).cast(Day)
pl.Series(["a"]).cast(pl.Time)
pl.Series(["a"]).cast(pl.Datetime)
pl.Series(["a"]).cast(pl.Datetime("us"))
pl.Series(["a"]).cast(dtype=pl.Time)
pl.Series([1, 2]).cast(pl.Categorical)
pl.Series([1]).cast(dtype=pl.Categorical)
pl.Series([1]).cast(dtype=pl.List(pl.Int64))
pl.Series(["a"]).cast(pl.Categorical).cast(pl.UInt32)
pl.Series(["1"]) + pl.Series([1, 2.5])
2 / pl.Series(["2"])
pl.Series([1]) ** "2"
pl.Series(["2025-01-01"]).cast(pl.Date, strict=False)
"values: %s" % pl.Series([1.2])
pl.Series(["x"], dtype=pl.String).cast(pl.Time)
pl.Series("name", ["x"]).cast(pl.Date)
pl.Series([1.0]).cast(pl.Categorical)
pl.Series(["x", None]) + 1
pl.Series([1]) + 2
pl.Series(["x"], **options) + 1
pl.Series([1]).cast(pl.List)
pl.Series([]).cast(Day)
"#;
    let diagnostics = check(source, CURRENT);
    assert_eq!(lines(&diagnostics), (3..=15).collect::<Vec<_>>());
    assert_eq!(diagnostics[9].evidence.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 4);
    for replacement in [
        ".str.to_date()",
        ".str.to_time()",
        ".str.to_datetime()",
        ".cast(pl.String).cast(pl.Categorical)",
    ] {
        assert!(fixed.contains(replacement), "{fixed}");
    }
    assert_eq!(check(&fixed, CURRENT).len(), 9);
}

#[test]
fn expression_operators_maps_lists_and_selectors() {
    let source = r#"import polars as pl
import polars.selectors as cs
e = pl.col("x")
s = pl.Series([1])
len(e)
sorted(e)
max(s)
(e > 1) and (e < 3)
s or s
not (e == 3)
e and 1
e > 0 ^ e <= 4
None != s
e == None
e.list.get(1,)
s.list.get(1, # offset
)
e.map_elements(lambda x: x + 1.5, return_dtype=pl.Float64)
e.map_batches(fn)
cs.integer() | pl.col("x")
pl.col(name) & cs.all()
e.list.get(0, **kwargs)
e.list.get(1, null_on_oob=False)
s.map_elements(fn)
e.map_elements(fn, pl.Int64)
e.map_batches(fn, **options)
e.map_elements(lambda x: y + 1, return_dtype=pl.Int64)
(e is None) or False
(e > 0) & (e < 5)
cs.integer() | cs.string()
len(e, 2)
"#;
    let diagnostics = check(source, "");
    assert_eq!(
        lines(&diagnostics),
        [5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 19, 20, 21]
    );
    assert_eq!(diagnostics[13].evidence.len(), 2);
    assert_eq!(&source[diagnostics[13].range], "pl.col(\"x\")");
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 11, "{fixed}");
    for replacement in [
        "e.len()",
        "e.sort()",
        "(e > 1) & (e < 3)",
        "s | s",
        "~(e == 3)",
        "(e > 0) ^ (e <= 4)",
        "s.is_not_null()",
        "e.is_null()",
        "get(1, null_on_oob=True)",
        "(e + 1.5)",
        "cs.by_name(\"x\")",
    ] {
        assert!(
            fixed.contains(replacement),
            "{replacement} missing: {fixed}"
        );
    }
    assert_eq!(check(&fixed, "").len(), 4);
}

#[test]
fn all_union_arms_must_support_the_operation() {
    let source = r#"import polars as pl
from typing import Any
def process(frame: pl.DataFrame | pl.LazyFrame, elem: pl.Series | pl.Expr, unknown, mixed: pl.Expr | int, partial: pl.Series | Any):
    frame.join(frame, join_nulls=True)
    elem == None
    elem.shift(n=None)
    elem.qcut
    elem.map_elements(lambda v: v + 1, return_dtype=pl.Int32)
    frame.pivot(columns="id")
    elem.map_batches(fn)
    len(elem)
    unknown == None
    unknown.cut([1])
    mixed == None
    partial.list.get(1)
class Custom(pl.DataFrame):
    def join(self, other, join_nulls):
        pass
Custom().join(None, join_nulls=True)
def shadow(pl, len, cs):
    pl.concat([], how="horizontal", strict=True)
    pl.read_csv("f", dtypes={})
    pl.Utf8
    pl.Series([1]).cast(pl.Categorical)
    len(mixed)
def shadow_builtin(len, e: pl.Expr):
    len(e)
"#;
    let diagnostics = check(source, CURRENT);
    assert_eq!(lines(&diagnostics), [4, 5, 6, 7, 8]);
    for d in diagnostics {
        assert!(matches!(&d.evidence[0].fact, Fact::Type(ty) if ty.matched_fqns.len() == 2));
    }
}

#[test]
fn sequential_columns_only_merge_independent_expressions() {
    let source = r#"import polars as pl
df = pl.LazyFrame()
x = pl.col("x")
df.with_columns(a=x + 1,).with_columns(b=x + 2)
df.with_columns(a=x).with_columns(b=pl.col("a") + 2)
df.with_columns(a=x).with_columns(a=x + 2)
df.with_columns(a=x).with_columns(b=x + 2, # keep
)
df.with_columns(**kwargs).with_columns(b=x)
df.with_columns(a=x).with_columns(b=pl.all())
df.with_columns(ab=x).with_columns(b="a" + "b")
"#;
    let diagnostics = check(source, CURRENT);
    assert_eq!(diagnostics.len(), 7);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(
        fixed.contains("df.with_columns(a=x + 1, b=x + 2)"),
        "{fixed}"
    );
    assert_eq!(check(&fixed, CURRENT).len(), 6);
}

#[test]
fn safe_edits_require_their_own_version_floor() {
    let source = r#"import polars as pl
from polars import union as stack
pl.Utf8
pl.Series([1]).cut
stack([], how="horizontal", strict=True)
pl.concat([], strict=True, how="horizontal", # preserve
)
pl.read_avro("f")
pl.DataFrame().write_avro("f")
pl.Categorical(ordering="lexical")
pl.Categorical(ordering="physical")
pl.Series(["1"]).cast(pl.Date)
pl.Series(["1"]) + 2
pl.concat([], how="vertical", strict=True)
pl.concat([], how="horizontal", strict=False)
"#;
    for (spec, reports, safe) in [
        ("", 10, 0),
        ("==0.20.2", 1, 0),
        ("==0.20.3", 1, 1),
        ("==2.0rc1", 1, 1),
        (">=1.0", 10, 1),
        ("==2.0", 9, 3),
        ("==2.1rc1", 9, 3),
        ("==2.1", 10, 3),
    ] {
        let config = if spec.is_empty() {
            String::new()
        } else {
            format!("[library-versions]\npolars='{spec}'")
        };
        let diagnostics = check(source, &config);
        assert_eq!(diagnostics.len(), reports, "{spec}: {diagnostics:?}");
        let (fixed, count) = apply_fixes(source, &diagnostics, false);
        assert_eq!(count, safe, "{spec}: {fixed}");
        assert_eq!(check(&fixed, &config).len(), reports - safe);
    }
}

#[test]
fn exposed_spelling_splats_and_module_mutation_never_get_safe_fixes() {
    let source = r#"from __future__ import annotations
import polars as pl
def f(x: pl.Utf8) -> pl.Categorical(ordering="lexical"): ...
print(f"{pl.Utf8=}")
print(f"{pl.Categorical(ordering='lexical')=}")
print(t"{pl.Utf8}")
pl.Categorical(ordering="lexical", **options)
pl.concat([], how="horizontal", strict=True, **options)
"#;
    let diagnostics = check(source, &format!("python-version='3.14'\n{CURRENT}"));
    assert_eq!(lines(&diagnostics), [3, 3, 4, 5, 6, 7, 8]);
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    let writes = "import polars as pl\np = pl\np.String = str\npl.Utf8\n";
    assert_eq!(apply_fixes(writes, &check(writes, CURRENT), false).1, 0);
}

#[test]
fn quoted_parameter_rewrites_require_pep701_inside_f_strings() {
    let source = r#"import polars as pl
f"{pl.LazyFrame().collect(streaming=True)}"
"#;
    for (python, fixed) in [("3.11", false), ("3.12", true)] {
        let config = format!("python-version='{python}'\n{CURRENT}");
        let diagnostics = check(source, &config);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0]
                .fix
                .as_ref()
                .map(ruff_diagnostics::Fix::applicability),
            fixed.then_some(Applicability::Unsafe)
        );
        let (output, _) = apply_fixes(source, &diagnostics, true);
        assert_eq!(check(&output, &config).is_empty(), fixed);
    }
}

#[test]
fn cross_file_evidence_and_first_party_shadowing() {
    let project = super::TempWorkspace::new("polars_evidence");
    let origin = project.write("fields.py", "import polars as pl\nexpr = pl.col('x')\n");
    let source =
        "import polars, fields\nfields.expr == None\npolars.Categorical(ordering='lexical')\n";
    let path = project.write("consumer.py", source);
    let run = || {
        check_fixture_hermetic(source, &path, &rules(), &Config::default(), Some(&path)).diagnostics
    };
    let diagnostics = run();
    assert_eq!(lines(&diagnostics), [2, 3]);
    let proof = &diagnostics[0].evidence;
    assert_eq!(&source[proof[0].range], "fields.expr");
    let note = proof[1].origin.as_ref().unwrap();
    assert_eq!(note.path, origin);
    assert_eq!(note.location.unwrap().line.get(), 2);
    project.write(
        "polars.py",
        "class Expr: pass\ndef col(name): return Expr()\nclass Categorical: pass\n",
    );
    assert!(run().is_empty());
}
