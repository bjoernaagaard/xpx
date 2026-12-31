use std::path::Path;

use xpx::registry::{RuleSet, Severity};

fn assert_calls(source: &str, expected: &[&str]) {
    let rules = RuleSet::from_selectors(&["dask".into()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("analysis.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    let calls: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diag| {
            assert_eq!(diag.rule.id, "dask/apply-axis-0-unsupported");
            assert_eq!(diag.severity, Severity::Error);
            assert!(diag.fix.is_none());
            &source[diag.range]
        })
        .collect();
    assert_eq!(calls, expected, "{source}");
}

#[test]
fn axis_is_keyword_only_and_defaults_to_index() {
    assert_calls(
        r#"from dask import dataframe as dd
frame = dd.read_csv(path)
result = frame.apply(total, axis=0).compute()
frame.apply(function=total, axis="index")
frame.apply(total, 1)
frame.apply(total, *extra, meta=meta)
frame.apply(total, axis=1)
frame.apply(total, axis="columns")
frame.apply(total, axis=choice)
frame.apply(total, axis=False)
frame.apply(total, axis=0.0)
frame.apply(total, **options)
frame.apply(total, axis=0, **options)
frame.apply(axis=0)
with pytest.raises(NotImplementedError):
    frame.apply(total)
"#,
        &[
            "frame.apply(total, axis=0)",
            "frame.apply(function=total, axis=\"index\")",
            "frame.apply(total, 1)",
            "frame.apply(total, *extra, meta=meta)",
        ],
    );
}

#[test]
fn recognizes_dataframe_readers_and_pandas_input_not_series() {
    assert_calls(
        r"import dask.dataframe
from dask.dataframe import from_pandas as partition, read_json as load
from pandas import DataFrame as Table, Series
pdf = Table(data)
frame = partition(data=pdf, npartitions=2)
frame.apply(sum)
partition(Table(data)).apply(mean)
load(path).apply(clean)
dask.dataframe.read_sql_table(table, db, 'key').apply(clean)
pdf.apply(sum)
partition(Series(data)).apply(clean)
partition(pdf['x']).apply(clean)
partition(data).apply(clean)
load(path, typ='series').apply(clean)
load(path, meta=('x', int)).apply(clean)
load(path, engine=custom).apply(clean)
frame['x'].apply(clean)
frame.x.apply(clean)
frame.groupby('x').apply(clean)
frame[['x']].groupby('x').apply(clean)
frame.compute().apply(clean)
",
        &[
            "frame.apply(sum)",
            "partition(Table(data)).apply(mean)",
            "load(path).apply(clean)",
            "dask.dataframe.read_sql_table(table, db, 'key').apply(clean)",
        ],
    );
}

#[test]
fn parquet_columns_can_select_a_series_positionally_or_by_keyword() {
    assert_calls(
        r"from dask.dataframe import read_parquet as read
cols = ['x']
read(p).apply(f)
read(p, None).apply(f)
read(p, cols).apply(f)
read(p, columns=['x']).apply(f)
read(p, 'x').apply(f)
read(p, columns='x').apply(f)
read(p, columns=choice).apply(f)
read(*args).apply(f)
read(p, **options).apply(f)
",
        &[
            "read(p).apply(f)",
            "read(p, None).apply(f)",
            "read(p, cols).apply(f)",
            "read(p, columns=['x']).apply(f)",
        ],
    );
}

#[test]
fn list_and_index_projections_track_the_frame_binding() {
    assert_calls(
        r"import dask.dataframe as dd
import pandas as pd
df = dd.read_csv(path)
features = df.dtypes[df.dtypes != 'object'].index
df[features] = df[features].apply(normalize)
part = df[['x']]
part.apply(total)
df[df.columns].apply(total)
cols = pd.Index(['x'])
df[cols].apply(total)
df[unknown].apply(total)
df[other.dtypes[mask].index].apply(total)
df[other.columns].apply(total)
df['x'][['a']].apply(total)
def nested():
    df = dd.read_csv(other_path)
    df[features].apply(total)
",
        &[
            "df[features].apply(normalize)",
            "part.apply(total)",
            "df[df.columns].apply(total)",
            "df[cols].apply(total)",
        ],
    );
}

#[test]
fn requires_unambiguous_origins_even_across_scopes() {
    assert_calls(
        r"import dask.dataframe as dd
import pandas as pd
if use_csv:
    data = dd.read_csv(path)
else:
    data = dd.read_json(path)
data.apply(total)

def local(dd, frame):
    frame.apply(total)
    dd.read_csv(path).apply(total)
    data.apply(local_total)

def generic[dd]():
    dd.read_csv(path).apply(total)

def other[pd]():
    dd.from_pandas(pd.DataFrame()).apply(total)

def shadow[data]():
    data.apply(total)

mixed = dd.read_csv(path)
if small:
    mixed = pd.DataFrame()
mixed.apply(total)
columns = ['x']
if one:
    columns = 'x'
data[columns].apply(total)

def f(): return f()
f().apply(total)
x = x.copy()
x.apply(total)
y = y[['x']]
y.apply(total)
",
        &["data.apply(total)", "data.apply(local_total)"],
    );
    for source in [
        "import dask.dataframe as dd\nfrom compat import *\ndd.read_csv(p).apply(f)",
        "import dask.dataframe as dd\ndd.read_csv(p).apply(f)\ndd = fake",
        "from dask.dataframe import read_csv as read\ndef replace():\n    global read\n    read = fake\nread(p).apply(f)",
        "import dask.dataframe as dd\nimport pandas as pd\npd = fake\ndd.from_pandas(pd.DataFrame()).apply(f)",
        "import dask.dataframe as dd\nframe = dd.read_csv(p)\ndef replace():\n    global frame\n    frame = fake\nframe.apply(f)",
    ] {
        assert_calls(source, &[]);
    }
}
