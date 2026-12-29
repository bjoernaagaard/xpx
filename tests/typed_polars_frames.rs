#![cfg(feature = "typed")]

use ruff_diagnostics::Applicability;
use std::path::Path;
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::RuleSet;
use xpx::types::{TypeUncertainty, check_source_hermetic};

const RULES: &[&str] = &[
    "polars/polars-assert-frame-equals",
    "polars/polars-collect-then-lazy",
    "polars/polars-collect-then-write",
    "polars/polars-concat-in-loop",
    "polars/polars-eager-read-before-query",
    "polars/polars-groupby-join-over",
    "polars/polars-join-asof-unsorted",
    "polars/polars-join-without-validate",
    "polars/polars-lazy-schema-property",
    "polars/polars-pandas-api-name",
    "polars/polars-pandas-round-trip",
    "polars/polars-row-iteration",
    "polars/polars-sort-then-head",
    "polars/polars-streaming-order",
];

fn check(source: &str, config: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(
        &RULES.iter().map(|&s| s.to_owned()).collect::<Vec<_>>(),
        &[],
    )
    .unwrap();
    let config = Config::parse_xpx_toml(config, Path::new("."), None).unwrap();
    let result = check_source_hermetic(source, Path::new("frames.py"), &rules, &config);
    assert!(result.io_error.is_none(), "{:?}", result.io_error);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    for report in &result.diagnostics {
        assert!(report.rule.requires_types());
        assert!(!report.evidence.is_empty(), "{}", report.rule.id);
        for proof in &report.evidence {
            assert!(proof.origin.is_none());
            assert_ne!(&source[proof.range], "");
            let Fact::Type(ty) = &proof.fact else {
                panic!("missing type for {}", report.rule.id)
            };
            assert!(ty.matched && ty.uncertainty == TypeUncertainty::None);
            assert!(
                ty.matched_fqns
                    .iter()
                    .any(|class| class.module.starts_with("polars.") || class.name == "Special")
            );
            assert!(ty.display_summary.is_some());
        }
    }
    result.diagnostics
}

#[test]
fn frame_rules_have_receiver_evidence_and_scoped_fixes() {
    let source = r#"
import polars as p
from polars import concat as stack, from_pandas as back
df = p.DataFrame()
lf = df.lazy()
other = p.DataFrame()
assert df.equals(other)
lf.collect().lazy()
lf.collect().write_ipc("data.arrow")
result = p.DataFrame()
for chunk in chunks:
    result = stack([result, chunk])
p.read_ndjson("input").lazy().select("key")
df.join(df.group_by("key").agg(total=p.col("x").sum()), on="key", validate="m:1")
df.join_asof(other, on="key", check_sortedness=False)
df.join(other, on="key")
lf.columns
df.isna()
back(df.to_pandas())
sum(row["key"] for row in df.iter_rows(named=True))
df.sort(["key"]).head(4)
lf.unpivot().head(3).collect()
"#;
    let reports = check(source, "");
    assert_eq!(reports.iter().map(|r| r.rule.id).collect::<Vec<_>>(), RULES);
    assert_eq!(
        reports[0]
            .evidence
            .iter()
            .map(|e| &source[e.range])
            .collect::<Vec<_>>(),
        ["df", "other"]
    );
    assert_eq!(&source[reports[3].evidence[0].range], "p.DataFrame()");
    assert_eq!(&source[reports[6].range], "False");
    let (fixed, count) = apply_fixes(source, &reports, true);
    assert_eq!(count, 11, "{fixed}");
    for expected in [
        "assert_frame_equal(df, other)",
        "lf.sink_ipc(\"data.arrow\")",
        "result = stack([result, *(chunk for chunk in chunks)])",
        "p.scan_ndjson(\"input\").select",
        "check_sortedness=True",
        "lf.collect_schema().names()",
        "df.is_null()",
        "df[\"key\"].sum()",
        "df.bottom_k(4, by=[\"key\"])",
    ] {
        assert!(fixed.contains(expected), "{fixed}");
    }
    assert_eq!(check(&fixed, "").len(), 3);
}

#[test]
fn query_options_and_assert_messages_keep_the_diagnostic_without_a_rewrite() {
    let source = r#"
import polars as pl
from polars import read_csv as load
df = pl.DataFrame()
lf = pl.LazyFrame()
assert df.equals(df), "comparison"
lf.collect(engine="streaming").lazy()
lf.collect(engine="streaming").write_csv(path)
load("input").lazy().filter(condition)
df.sort(pl.col("x")).head()
sum(row[0] for row in df.iter_rows() if row[1])
df.join(df.group_by("x").agg(pl.len()), on="y", validate="m:1")
assert df.equals(df, null_equal=False)
pl.read_csv(path, use_pyarrow=True).lazy().filter(condition)
pl.read_csv(path, **kw).lazy().select("x")
pl.read_csv(path).lazy().sort("x")
lf.collect().write_json(path)
df.sort("x").head(-1)
"#;
    let reports = check(source, "");
    assert_eq!(
        reports.iter().map(|r| r.rule.name).collect::<Vec<_>>(),
        [
            "polars-assert-frame-equals",
            "polars-collect-then-lazy",
            "polars-collect-then-write",
            "polars-eager-read-before-query",
            "polars-sort-then-head",
            "polars-row-iteration",
            "polars-groupby-join-over",
        ]
    );
    assert!(reports.iter().all(|d| d.fix.is_none()));
}

#[test]
fn frame_unions_are_evidence_but_mixed_or_dynamic_types_are_not() {
    let source = r#"
import polars as pl
from typing import Any
FrameType = pl.DataFrame | pl.LazyFrame
def use(frame: FrameType, series: pl.Series, mixed: pl.DataFrame | str, uncertain: pl.DataFrame | Any, unknown):
    frame.join(frame, on="x")
    frame.join_asof(frame, check_sortedness=False)
    frame.sort("x", descending=True).head(3)
    frame.groupby("x")
    series.notna()
    series.iloc[0]
    frame.width
    uncertain.join(frame, on="x")
    mixed.join(frame, on="x")
    unknown.collect().lazy()
    unknown.groupby("x")
    unknown.columns
    assert pl.DataFrame().equals(unknown)
    pl.from_pandas(unknown.to_pandas())
def shadow(pl, sum, df: FrameType):
    pl.read_csv("input").lazy().select("x")
    pl.from_pandas(pl.DataFrame().to_pandas())
    sum(row[0] for row in df.iter_rows())
if hasattr(pl, "groupby"):
    pl.DataFrame().groupby("x")
if pl.__version__ < "2.0":
    pl.Series().isna()
try:
    pl.DataFrame().loc
except (TypeError, AttributeError):
    pass
"#;
    let reports = check(source, "");
    assert_eq!(reports.len(), 6, "{reports:?}");
    let Fact::Type(ty) = &reports[0].evidence[0].fact else {
        unreachable!()
    };
    assert_eq!(ty.matched_fqns.len(), 2);
    assert!(reports[5].fix.is_none());
    let (fixed, _) = apply_fixes(source, &reports, true);
    assert!(fixed.contains("frame.top_k(3, by=\"x\")"));
    assert!(fixed.contains("series.is_not_null()"));
}

#[test]
fn safe_schema_edits_preserve_quotes_grouping_and_visible_source() {
    let source = r#"
from __future__ import annotations
import polars as pl
lf = pl.LazyFrame()
print(lf.schema, lf.columns, lf.dtypes, lf.width)
print(f"{pl.scan_csv('x').columns}", f'{(lf if ok else lf).width}')
print(f"{lf.schema=}", f"{(lf.width + 2)=}", t"{lf.columns}")
def f(x: lf.schema, len) -> lf.width:
    return lf.width
class Special(pl.LazyFrame):
    @property
    def schema(self): return ()
Special().schema
match x:
    case lf.width: pass
lf.columns = names
del lf.columns
"#;
    let reports = check(source, "");
    assert_eq!(reports.len(), 14, "{reports:?}");
    assert!(
        reports
            .iter()
            .filter_map(|r| r.fix.as_ref())
            .all(|f| f.applicability() == Applicability::Safe)
    );
    let (fixed, count) = apply_fixes(source, &reports, false);
    assert_eq!(count, 6, "{fixed}");
    assert!(fixed.contains("print(lf.collect_schema(), lf.collect_schema().names(), lf.collect_schema().dtypes(), len(lf.collect_schema()))"));
    assert!(fixed.contains(r#"print(f"{pl.scan_csv('x').collect_schema().names()}", f'{len((lf if ok else lf).collect_schema())}')"#));
    assert!(fixed.ends_with(source.split_once("print(f\"{lf.schema=}").unwrap().1));
    assert!(check(&fixed, "").iter().all(|r| r.fix.is_none()));
}

#[test]
fn width_does_not_introduce_a_shadowed_len() {
    for source in [
        "import polars as pl\ndef f[len](lf: pl.LazyFrame): return lf.width\n",
        "import polars as pl\ndef shadow():\n    global len\n    len = lambda x: 7\nshadow()\npl.LazyFrame().width\n",
    ] {
        let reports = check(source, "");
        assert_eq!(reports.len(), 1);
        assert!(reports[0].fix.is_none(), "{source}");
    }
}

#[test]
fn join_keys_require_an_unmodified_typed_producer_on_the_correct_side() {
    let source = r#"
import polars as pl
def f(a: pl.DataFrame, b: pl.DataFrame, unknown):
    a.join(b.unique("x"), on="x", how="left")
    a.unique("x").join(b, on="x", how="right")
    a.unique("x").join(b.group_by("y").agg(pl.len()), left_on="x", right_on="y")
    a.join(b, on="x", how="semi")
    a.join(b, on="x", **options)
    a.join(b, on="x", validate="1:1")
    a.join(b, on="x", join_nulls=True)
    a.join(unknown.unique("x"), on="x", how="left")
    a.join(b.unique("x"), on="x", how="right")
    a.join(b.unique("x"), on="x")
    a.join(b.unique("y"), on="x", how="left")
    lookup = b.unique("x")
    lookup.extend(a)
    a.join(lookup, on="x", how="left")
"#;
    let reports = check(source, "");
    assert_eq!(reports.len(), 5, "{reports:?}");
    assert!(
        reports
            .iter()
            .all(|r| r.rule.name == "polars-join-without-validate" && r.fix.is_none())
    );
}

#[test]
fn swallowed_uniqueness_failures_do_not_suppress_join_warnings() {
    let source = r#"
import polars as pl
from contextlib import suppress
def checked(a: pl.DataFrame, b: pl.DataFrame):
    if b["x"].is_duplicated().any():
        raise ValueError
    return a.join(b, on="x", how="left")
def ignored(a: pl.DataFrame, b: pl.DataFrame):
    with suppress(ValueError):
        if b["x"].is_duplicated().any():
            raise ValueError
    return a.join(b, on="x", how="left")
def caught(a: pl.DataFrame, b: pl.DataFrame):
    try:
        assert b["x"].is_unique().all()
    except AssertionError:
        pass
    return a.join(b, on="x", how="left")
def final(a: pl.DataFrame, b: pl.DataFrame):
    try:
        if b["x"].is_duplicated().any():
            raise ValueError
    finally:
        return a.join(b, on="x", how="left")
def nested(a: pl.DataFrame, b: pl.DataFrame):
    if b["x"].is_duplicated().any():
        with suppress(ValueError):
            raise ValueError
    return a.join(b, on="x", how="left")
"#;
    let reports = check(source, "");
    assert_eq!(
        reports
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [12, 18, 24, 29]
    );
}

#[test]
fn streaming_order_uses_the_minimum_polars_version() {
    let source = r#"
import polars as pl
lf = pl.LazyFrame()
lf.join(lf, on="x", validate="1:1").head().collect()
lf.join(lf, on="x", validate="1:1", maintain_order="left").head().collect()
lf.unpivot().head().collect(engine="in-memory")
lf.unpivot(**args).head().collect()
lf.unpivot().sort("x", "y").head(1).collect()
"#;
    for (floor, count) in [
        ("<2", 0),
        ("==1.99", 0),
        (">=1.99", 1),
        ("==2.0", 1),
        (">=2.5", 1),
        (">=3.0", 1),
    ] {
        let config = format!("[library-versions]\npolars='{floor}'");
        let reports = check(source, &config);
        assert_eq!(reports.len(), count, "{floor}: {reports:?}");
        assert!(
            reports
                .iter()
                .all(|r| r.rule.name == "polars-streaming-order")
        );
    }
}
