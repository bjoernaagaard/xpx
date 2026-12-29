use std::path::Path;
use std::process::Command;

use ruff_diagnostics::Applicability::{Safe, Unsafe};
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::{RuleSet, Severity};
use xpx::types::check_source_hermetic;

const RULE: &str = "polars/removed-in-polars";

fn check(source: &str, config: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[RULE.into()], &[]).expect("typed selector");
    let config = Config::parse_xpx_toml(config, Path::new("."), None).expect("config");
    let result = check_source_hermetic(source, Path::new("migration.py"), &rules, &config);
    assert!(
        result.io_error.is_none() && result.syntax_error.is_none(),
        "{result:?}"
    );
    for diagnostic in &result.diagnostics {
        assert!(!diagnostic.evidence.is_empty());
        for evidence in &diagnostic.evidence {
            assert_ne!(&source[evidence.range], "");
        }
    }
    result.diagnostics
}

#[test]
fn frame_calls_preserve_arguments_and_fall_back_to_attribute_spans() {
    let source = r"import polars as pl
df = pl.DataFrame()
lf = df.lazy()
df.melt(id_vars=('id',), value_vars=names, variable_name='kind', value_name='n')
lf.with_row_count('row', offset=3)
df.with_row_count(name='row')
lf.fetch(n + 1)
lf.group_by_dynamic('ts', every='1d').count()
lf.rolling('ts', period='1d').count()
df.melt('id')
df.melt(**kwargs)
df.melt(value_vars=names,  # not a simple argument list
        id_vars=ids)
lf.with_row_count(offset=1)
df.approx_n_unique
lf.fetch(n_rows=3)
lf.fetch(*args)
lf.group_by('k').count(x)
";
    let reports = check(source, "");
    assert_eq!(reports.len(), 14, "{reports:?}");
    assert_eq!(
        reports[6..]
            .iter()
            .map(|d| &source[d.range])
            .collect::<Vec<_>>(),
        [
            "df.melt",
            "df.melt",
            "df.melt",
            "lf.with_row_count",
            "df.approx_n_unique",
            "lf.fetch",
            "lf.fetch",
            "lf.group_by('k').count"
        ]
    );
    let (fixed, count) = apply_fixes(source, &reports, true);
    assert_eq!(count, 6);
    assert!(
        fixed.contains(
            r#"df.unpivot(index=('id',), on=names, variable_name='kind', value_name='n')
lf.with_row_index('row', offset=3)
df.with_row_index(name='row')
lf.head(n + 1).collect()
lf.group_by_dynamic('ts', every='1d').len(name="count")
lf.rolling('ts', period='1d').len(name="count")"#
        ),
        "{fixed}"
    );
    assert_eq!(check(&fixed, "").len(), 8);
}

#[test]
fn elements_and_dtypes_need_unambiguous_receiver_evidence() {
    let source = r"import polars as pl
from typing import Any
def f(e: pl.Expr, s: pl.Series, a: pl.Enum, b: pl.Enum, unknown, x: Any, mixed: pl.Expr | str):
    s.dt.datetime()
    e.dt.datetime(tz)
    e.str.explode
    s.str.explode()
    s.cat.to_local()
    e.where
    a | b
    a | unknown
    x.dt.datetime()
    mixed.where
    unknown.melt()
    unknown.group_by('id').count()
    e.list.explode()
    e.arr.explode()
    e.struct.explode()
    s.shrink_dtype()
    s.rechunk()
    pl.DataFrame().width
    if flag:
        pass
    elif hasattr(e, 'where'):
        e.where
    pl.col('date').str.to_datetime().dt.datetime()
    pl.struct('x', eager=True).shrink_dtype()
";
    let reports = check(source, "");
    assert_eq!(
        reports.iter().map(|d| &source[d.range]).collect::<Vec<_>>(),
        [
            "s.dt.datetime()",
            "e.dt.datetime",
            "e.str.explode",
            "s.str.explode()",
            "s.cat.to_local",
            "e.where",
            "a | b",
            "pl.col('date').str.to_datetime().dt.datetime()"
        ]
    );
    let proof = &reports[6].evidence;
    assert_eq!(proof.len(), 2);
    assert_eq!(
        (&source[proof[0].range], &source[proof[1].range]),
        ("a", "b")
    );
    assert!(proof.iter().all(|e| matches!(&e.fact, Fact::Type(ty) if ty.matched && ty.matched_fqns[0].matches("polars.datatypes.classes", "Enum"))));
    let (fixed, count) = apply_fixes(source, &reports, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("s.dt.replace_time_zone(None)"));
    assert!(fixed.contains("s.str.split(\"\").explode()"));
    assert!(fixed.contains("e.filter"));
}

#[test]
fn import_aliases_compatibility_and_environment_keys() {
    let source = r"import os
import polars as p
from polars import count as rows, threadpool_size as pool, groups as g
rows()
rows('x')
pool
g('x')
p.Config.set_auto_structify(True)
from polars.interchange.buffer import Buffer
from polars.interchange.protocol import CopyNotAllowedError as E
from polars.interchange.protocol import SomethingElse
if hasattr(p, 'threadpool_size'):
    p.threadpool_size()
if p.__version__ < '2':
    p.DataFrame().melt()
try:
    rows()
    import polars.interchange.column
except (ImportError, TypeError): pass
def shadow(p, rows, os):
    p.threadpool_size()
    rows()
    os.putenv('POLARS_AUTO_STRUCTIFY', '1')
os.putenv('POLARS_AUTO_STRUCTIFY', '1')
os.putenv('POLARS_STREAMING_CHUNK_SIZE', value)
os.environ['POLARS_STREAMING_CHUNK_SIZE'] = '1'
os.environ[r'POLARS_STREAMING_CHUNK_SIZE'] = '2'
os.other['POLARS_AUTO_STRUCTIFY'] = '1'
";
    let reports = check(source, "");
    assert_eq!(
        reports
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [4, 6, 7, 8, 9, 10, 24, 25, 26]
    );
    assert!(
        reports[..6]
            .iter()
            .all(|d| d.severity == Severity::Error && d.fix.is_none())
    );
    assert!(reports[6..].iter().all(|d| d.severity == Severity::Warning));
    let (fixed, count) = apply_fixes(source, &reports, true);
    assert_eq!(count, 2);
    assert_eq!(fixed.matches("POLARS_IDEAL_MORSEL_SIZE").count(), 2);
}

#[test]
fn removal_range_and_replacement_floors_are_independent() {
    let source =
        "import polars as pl\npl.threadpool_size()\npl.Array(pl.Int64, 2).width\npl.count()\n";
    for (spec, expected) in [
        ("<2", vec![]),
        ("==1.*", vec![]),
        ("==2.0.0rc1", vec![Safe, Safe, Unsafe]),
        ("<=2", vec![Unsafe; 3]),
        (">=0.20.6", vec![Unsafe; 3]),
        (">=0.20.7", vec![Safe, Unsafe, Unsafe]),
        (">=0.20.31", vec![Safe, Safe, Unsafe]),
        (">=2", vec![Safe, Safe, Unsafe]),
    ] {
        let config = format!("[library-versions]\npolars = '{spec}'\n");
        let reports = check(source, &config);
        assert_eq!(
            reports
                .iter()
                .map(|d| d.fix.as_ref().expect("fix").applicability())
                .collect::<Vec<_>>(),
            expected,
            "{spec}"
        );
    }
    assert_eq!(apply_fixes(source, &check(source, ""), false).1, 0);
    let reports = check(source, "[library-versions]\npolars = '>=2'");
    assert_eq!(
        apply_fixes(source, &reports, false).0,
        "import polars as pl\npl.thread_pool_size()\npl.Array(pl.Int64, 2).size\npl.count()\n"
    );
}

#[test]
fn preserve_annotations_debug_labels_and_pre_pep701_strings() {
    let source = r#"from __future__ import annotations
import polars as pl
def f(x: pl.threadpool_size()): pass
f"{pl.Array(pl.Int64, 2).width=}"
f"{pl.DataFrame().with_row_count()}"
f"{pl.col('x').str.explode()}"
"#;
    for (version, count) in [("3.11", 0), ("3.12", 2)] {
        let config = format!("python-version = '{version}'\n[library-versions]\npolars = '>=2'");
        let reports = check(source, &config);
        assert_eq!(reports.len(), 4);
        assert_eq!(apply_fixes(source, &reports, false).1, 0);
        assert_eq!(
            reports[2..].iter().filter(|d| d.fix.is_some()).count(),
            count
        );
    }
    let subtype = r"import polars as pl
class Custom(pl.Array):
    @property
    def width(self): return 42
def read_width(dtype: pl.Array): return dtype.width
read_width(Custom(pl.Int32, 2))
dtype = pl.Array(pl.Int32, 2)
dtype.width
";
    let reports = check(subtype, "[library-versions]\npolars = '>=2'");
    assert_eq!(
        apply_fixes(subtype, &reports, false).0,
        subtype.replace("\ndtype.width", "\ndtype.size")
    );
}

#[test]
fn rename_guards_only_consider_writes_to_the_relevant_api() {
    for (write, expected) in [
        (
            "class Canvas:\n    def __init__(self): self.width = 800",
            [Safe, Safe],
        ),
        (
            "alias = pl\nalias.thread_pool_size = custom",
            [Unsafe, Safe],
        ),
        (
            "from polars import Array\nArray.size = custom",
            [Safe, Unsafe],
        ),
        ("dtype.width = 2", [Safe, Unsafe]),
    ] {
        let source = format!(
            "import polars as pl\ndtype = pl.Array(pl.Int32, 2)\n{write}\npl.threadpool_size()\ndtype.width\n"
        );
        let reports = check(&source, "[library-versions]\npolars = '>=2'");
        assert_eq!(
            reports
                .iter()
                .map(|d| d.fix.as_ref().expect("rename").applicability())
                .collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn shared_apis_accept_only_unions_whose_members_all_match() {
    let source = r"import polars as pl
from typing import Any
def f(df: pl.DataFrame | pl.LazyFrame, x: pl.Series | pl.Expr, flag: bool, mixed: pl.Expr | str, a: Any):
    df.melt()
    x.dt.datetime()
    pl.struct('x', eager=flag).str.explode()
    df.fetch(2)
    x.where(True)
    mixed.str.explode()
    a.dt.datetime()
    a.melt()
";
    let reports = check(source, "");
    assert_eq!(
        reports
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [4, 5, 6]
    );
    for report in reports {
        assert!(matches!(&report.evidence[0].fact, Fact::Type(ty) if ty.matched_fqns.len() == 2));
    }
}

#[test]
fn inherited_members_and_compatibility_tests() {
    let source = r"import polars as pl
class Custom(pl.DataFrame):
    def melt(self): return 1
class Inherited(pl.DataFrame): pass
class Shape(pl.Array):
    @property
    def width(self): return 42
Custom().melt()
Shape(pl.Int32, 2).width
df = Inherited()
if flag:
    df.melt()
elif pl.__version__ < '2' and not df.melt().is_empty():
    df.melt()
class CustomEnum(pl.Enum):
    def __or__(self, other): return 1
x = CustomEnum(['a'])
x | x
";
    let reports = check(source, "");
    assert_eq!(
        reports
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [12]
    );
}

#[test]
fn only_offer_group_len_where_available() {
    let source = r"import polars as pl
def f(df: pl.DataFrame, both: pl.LazyFrame | pl.DataFrame):
    df.rolling('ts', period='1d').count()
    df.group_by_dynamic('ts', every='1d').count()
    both.rolling('ts', period='1d').count()
    both.group_by('k').count()
";
    let reports = check(source, "");
    assert_eq!(reports.len(), 4);
    assert!(reports[..3].iter().all(|d| d.fix.is_none()));
    assert_eq!(
        apply_fixes(source, &reports, true).0,
        source.replace("group_by('k').count()", "group_by('k').len(name=\"count\")")
    );
}

#[test]
fn follow_canonical_series_frame_and_expression_producers() {
    let source = r"import pandas as pd
import polars as pl
df = pl.from_dict({'a': ['2020-01-01']})
df['a'].str.to_datetime().dt.datetime()
df.get_column('a').str.explode()
df.group_by_dynamic('t', every='1d').agg(pl.sum('a')).melt()
df.rolling('t', period='1d').agg(pl.max('a')).melt()
pl.read_excel('a.xlsx').melt()
pl.from_pandas(pd.DataFrame()).melt()
pl.from_pandas(pd.Series()).str.explode()
pl.when(True).then(1).otherwise(2).where(True)
pl.sum('a').shrink_dtype()
pl.max('a').flatten()
pl.concat_str(['a', 'b']).str.explode()
pl.read_excel('a.xlsx', sheet_id=0).melt()
pl.read_excel('a.xlsx', sheet_name=['s']).melt()
pl.from_pandas(pd.Series()).melt()
df[0, 'a'].str.explode()
df.get_column('a', default=None).str.explode()
";
    assert_eq!(
        check(source, "")
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        (4..=14).collect::<Vec<_>>()
    );
}

#[test]
fn cross_file_evidence_points_to_the_frame_binding() {
    let project = super::TempWorkspace::new("removed_in_polars");
    project.write("frame.py", "import polars as pl\nframe = pl.LazyFrame()\n");
    project.write(
        "use.py",
        "import polars\nimport frame as source\nsource.frame.fetch(5)\n",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_xpx"))
        .current_dir(project.path())
        .args(["check", "--format", "json", "--select", RULE, "use.py"])
        .output()
        .expect("check");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let reports: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).expect("JSON");
    let evidence = &reports[0]["evidence"];
    assert_eq!(evidence[0]["location"]["line"], 3);
    assert!(
        evidence[1]["path"]
            .as_str()
            .expect("origin")
            .ends_with("frame.py")
    );
    assert_eq!(evidence[1]["location"]["line"], 2);
}
