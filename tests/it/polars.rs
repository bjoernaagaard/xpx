use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

#[test]
fn list_to_struct_requires_explicit_fields_on_direct_polars_receivers() {
    let source = r"import polars as pl
from polars import Series as S, col as column
column('x').list.to_struct(upper_bound=3)
pl.col('x').list.to_struct(n_field_strategy='max_width', upper_bound=3)
S([[1]]).list.to_struct()
S([[1]]).list.to_struct(fields=lambda i: f'f{i}')
column('x').list.to_struct(lambda i: str(i))
column('x').list.to_struct(lambda i: str(i), upper_bound=4)
column('x').list.to_struct(['a'])
S([[1]]).list.to_struct(fields=names)
column('x').list.to_struct(**opts)
column('x').list.to_struct(*args, upper_bound=3)
column('x').arr.to_struct()
pl.DataFrame(data).to_struct()
other.list.to_struct()
expr = column('x')
expr.list.to_struct()
column('x').alias('y').list.to_struct()
def shadowed(pl, S, column):
    pl.col('x').list.to_struct()
    S([]).list.to_struct()
    column('x').list.to_struct()
";
    let rules = polars_rules("polars/polars-list-to-struct-explicit-fields");
    let path = Path::new("struct.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[d.range])
        .collect();
    assert_eq!(
        spans,
        [
            "upper_bound=3",
            "n_field_strategy='max_width'",
            "to_struct",
            "lambda i: f'f{i}'",
            "lambda i: str(i)",
            "upper_bound=4"
        ]
    );
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none() && d.severity == xpx::registry::Severity::Warning && d.message == "Polars 2.x list.to_struct needs a sequence of field names. The number of names sets the output width."));
    for include_unsafe in [false, true] {
        let (output, count) = apply_fixes(source, &result.diagnostics, include_unsafe);
        assert_eq!((output.as_str(), count), (source, 0));
        assert!(
            xpx::check_source(&output, path, &rules)
                .syntax_error
                .is_none()
        );
    }
    let disabled = polars_rules("polars/polars-dataframe-orient");
    assert!(
        xpx::check_source(source, path, &disabled)
            .diagnostics
            .is_empty()
    );
    for source in [
        "pl.col('x').list.to_struct()",
        "import polars as pl\nfrom polars import Series as S\npl = other\nS = other\npl.col('x').list.to_struct()\nS([]).list.to_struct()",
        "import polars as pl\nif condition:\n    import other as pl\npl.col('x').list.to_struct()",
    ] {
        let result = xpx::check_source(source, path, &rules);
        assert!(result.syntax_error.is_none() && result.diagnostics.is_empty());
    }
}

fn polars_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid polars rule selector")
}

#[test]
fn polars_silent_dtype_coercion_example_and_fix() {
    let source = "\
import polars as pl

frame = frame.with_columns(pl.col('amount').cast(pl.Float64, strict=False))
ok = frame.with_columns(pl.col('amount').cast(pl.Float64, strict=True))
";
    let rule_set = polars_rules("polars/polars-silent-dtype-coercion");
    let res = xpx::check_source(source, Path::new("sample.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    assert_eq!(res.diagnostics[0].location.line.get(), 3);

    // Unsafe fix only applies when include_unsafe=true.
    let (_, safe_count) = apply_fixes(source, &res.diagnostics, false);
    assert_eq!(safe_count, 0);

    let (fixed, unsafe_count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(unsafe_count, 1);
    assert_eq!(
        fixed,
        "\
import polars as pl

frame = frame.with_columns(pl.col('amount').cast(pl.Float64))
ok = frame.with_columns(pl.col('amount').cast(pl.Float64, strict=True))
"
    );
}

#[test]
fn polars_cast_only_fixes_proven_origins() {
    let source = r#"import polars as pl
from polars import Series as S
class Serializer:
    def cast(self, value, *, strict=True):
        return value, strict
s = S(["bad"])
print(Serializer().cast("ok", strict=False))
print(s.cast(pl.Int64, strict=False).to_list())
print(pl.Series(["bad"]).cast(pl.Int64, strict=False).to_list())
pl.DataFrame({"n": ["bad"]}).cast(pl.Int64, strict=False)
pl.LazyFrame({"n": ["bad"]}).cast(pl.Int64, strict=False)
pl.col("x").cast(pl.Int64, strict=True)
pl.Series(["1"]).cast(pl.Int64, strict=flag)
x = pl.Series(["1"]) if ready else other
x.cast(int, strict=False)
y = pl.Series(["1"])
y = Serializer()
y.cast(int, strict=False)
pl.Series(["1"]).head().cast(int, strict=False)
def f(pl, unknown):
    pl.col("x").cast(int, strict=False)
    unknown.cast(int, strict=False)
"#;
    let rules = polars_rules("polars/polars-silent-dtype-coercion");
    let path = Path::new("sample.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[d.range])
        .collect();
    assert_eq!(
        spans,
        [
            "s.cast(pl.Int64, strict=False)",
            "pl.Series([\"bad\"]).cast(pl.Int64, strict=False)",
            "pl.DataFrame({\"n\": [\"bad\"]}).cast(pl.Int64, strict=False)",
            "pl.LazyFrame({\"n\": [\"bad\"]}).cast(pl.Int64, strict=False)",
        ]
    );
    assert!(result.diagnostics.iter().all(|d| {
        d.fix
            .as_ref()
            .is_some_and(|f| f.applicability().is_unsafe())
    }));
    let (safe, count) = apply_fixes(source, &result.diagnostics, false);
    assert_eq!((safe.as_str(), count), (source, 0));
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("Serializer().cast(\"ok\", strict=False)"));
    assert!(fixed.contains("s.cast(pl.Int64).to_list()"));
    assert!(fixed.contains("pl.Series([\"bad\"]).cast(pl.Int64).to_list()"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn polars_cast_rejects_rebound_imports() {
    let source = "import polars as pl\nfrom polars import Series as S\npl = other\nS = factory\npl.Series([]).cast(int, strict=False)\nS([]).cast(int, strict=False)\n";
    let rules = polars_rules("polars/polars-silent-dtype-coercion");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none() && result.diagnostics.is_empty());
}

#[test]
fn polars_cast_with_comment_reports_without_fix() {
    let source = "import polars as pl\npl.Series(['1']).cast(pl.Int64, strict=(\n    # preserve comment\n    False\n))\n";
    let rules = polars_rules("polars/polars-silent-dtype-coercion");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}

#[test]
fn polars_row_lag_on_time_series_variants_and_evidence() {
    let source = "\
import polars as pl

def by_sort(df: pl.DataFrame):
    return df.sort('ts').with_columns(
        a=pl.col('y').shift(),
        b=pl.col('y').shift(-1),
        c=pl.col('y').pct_change(n=2),
        d=pl.col('y').rolling_sum(window_size=7),
        e=pl.col('y').rolling_mean_by('ts', window_size='7d'),
    )

def by_parse(df: pl.DataFrame):
    df = df.with_columns(pl.col('raw').str.to_datetime())
    return df.with_columns(pl.col('y').diff(1))

def regularized_join_asof(df: pl.DataFrame, other: pl.DataFrame):
    return df.sort('date').join_asof(other, on='date').with_columns(pl.col('y').shift(1))

def regularized_dynamic(df: pl.DataFrame):
    return df.sort('dt').group_by_dynamic('dt', every='1d').agg(pl.col('y').shift(1))

def non_time(df: pl.DataFrame):
    return df.sort('account_id').with_columns(pl.col('y').shift(1), pl.col('y').rolling_mean(3))
";
    let rule_set = polars_rules("polars/polars-row-lag-on-time-series");
    let res = xpx::check_source(source, Path::new("ts.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![5, 6, 7, 8, 14]);
}

#[test]
fn polars_row_lag_on_time_series_module_level_scope() {
    let source = "\
import polars as pl

dates = pl.date_range(start, end, eager=True)
out = df.with_columns(pl.col('y').shift(1), pl.col('y').rolling_std(5))
";
    let rule_set = polars_rules("polars/polars-row-lag-on-time-series");
    let res = xpx::check_source(source, Path::new("mod_ts.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 2);
}

#[test]
fn categorical_requires_both_polars_symbols() {
    let source = "from polars import Series as S, Categorical as C
import polars as pl
S(values, dtype=C)
S(values, dtype=other.Categorical)
other.Series(values, dtype=C)
def f(C):
    S(values, dtype=C)
pl = other
pl.Series(values, dtype=C)
";
    let rules = polars_rules("polars/polars-categorical-vs-enum");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].location.line.get(), 3);
}

#[test]
fn nested_lists_require_an_explicit_orientation() {
    let source = r#"from polars import DataFrame as Frame
Frame([[1]], schema=(["x"]),)
Frame([[1]], schema=["x"], **options)
Frame([[1], 2], schema=["x"])
Frame([[1]], schema=["x"], orient="col")
"#;
    let rules = polars_rules("polars/polars-dataframe-orient");
    let path = Path::new("sample.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"schema=(["x"]), orient="row",)"#));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn sql_only_binds_a_single_known_frame() {
    let source = r#"import polars as pl
df = pl.DataFrame()
pl.sql("select * from df")
pl.sql("SELECT * FROM df JOIN other ON df.x = other.x")
pl.sql("SELECT 1")
pl.sql(dynamic)
pl.SQLContext(df=df).execute("SELECT * FROM df")
pl.sql(f"SELECT * FROM df WHERE a > {n}")
pl.sql("SELECT * FROM (SELECT * FROM df)")
def query():
    df = pl.sql("SELECT * FROM df")
    return df
"#;
    let rules = polars_rules("polars/polars-sql-frame-globals");
    let path = Path::new("sample.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 5);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"pl.SQLContext(frames={"df": df}).execute("select * from df")"#));
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn sql_explains_local_scope_without_fixing_local_frames() {
    let source = r#"import polars as pl

def run():
    only_local_table = pl.DataFrame({"x": [7]})
    return pl.sql("SELECT * FROM only_local_table").collect()

df = pl.DataFrame({"x": [7]})
pl.sql("SELECT * FROM df")
pl.sql(f"SELECT * FROM df WHERE x > {n}")
pl.sql("SELECT 1")
pl.sql(dynamic)
pl.SQLContext(df=df).execute("SELECT * FROM df")
other.sql("SELECT * FROM df")
def shadowed(pl):
    pl.sql("SELECT * FROM df")
"#;
    let rules = polars_rules("polars/polars-sql-frame-globals");
    let path = Path::new("sql.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    assert_eq!(result.diagnostics.len(), 3);
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[d.range])
        .collect();
    assert_eq!(
        spans,
        [
            r#"pl.sql("SELECT * FROM only_local_table")"#,
            r#"pl.sql("SELECT * FROM df")"#,
            r#"pl.sql(f"SELECT * FROM df WHERE x > {n}")"#,
        ]
    );
    for diagnostic in &result.diagnostics {
        assert_eq!(
            diagnostic.message,
            "Polars SQL can resolve table names from the surrounding Python scope, including local variables. Use SQLContext with explicit frame bindings to make the inputs clear."
        );
        assert_eq!(diagnostic.evidence.len(), 1);
        assert_eq!(&source[diagnostic.evidence[0].range], "pl.sql");
    }
    assert!(result.diagnostics[0].fix.is_none());
    assert!(
        result.diagnostics[1]
            .fix
            .as_ref()
            .unwrap()
            .applicability()
            .is_unsafe()
    );
    assert!(result.diagnostics[2].fix.is_none());
    let (unchanged, safe_count) = apply_fixes(source, &result.diagnostics, false);
    assert_eq!((unchanged.as_str(), safe_count), (source, 0));
    let (fixed, unsafe_count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(unsafe_count, 1);
    assert_eq!(
        fixed,
        source.replacen(
            r#"pl.sql("SELECT * FROM df")"#,
            r#"pl.SQLContext(frames={"df": df}).execute("SELECT * FROM df")"#,
            1
        )
    );
    assert!(
        xpx::check_source(&fixed, path, &rules)
            .syntax_error
            .is_none()
    );
    let disabled = polars_rules("polars/polars-dataframe-orient");
    assert!(
        xpx::check_source(source, path, &disabled)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn incomplete_when_excludes_assignments_and_continued_chains() {
    let source = "from polars import when as choose
df.select(choose(p).then(x))
partial = choose(p).then(x)
choose(p).then(x).when(q).then(y).otherwise(z)
choose(p).then(x).otherwise(z)
other.when(p).then(x)
";
    let rules = polars_rules("polars/polars-when-without-otherwise");
    let path = Path::new("sample.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("df.select(choose(p).then(x).otherwise(None))"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

const EAGER_READ_BEFORE_QUERY: &str = "polars/polars-eager-read-before-query";

#[test]
fn eager_read_before_query_fixes_only_the_read_and_lazy_prefix() {
    let source = r#"import polars as pl
from polars import col as column

expr = pl.col("x")
pl.read_parquet("data.parquet").lazy().filter(expr > 1).select("x")
pl.read_csv('data.csv').lazy().filter(column('active') == True)
(
    pl.read_ipc(
        'events' ".arrow",
    ).lazy()
    .select('id', 'value')
)
pl.read_ndjson('events.ndjson').lazy().filter(pl.col('status') != 'closed')
"#;
    let cases = [
        (
            r#"pl.read_parquet("data.parquet").lazy()"#,
            "pl.read_parquet",
            "scan_parquet",
            r#"pl.scan_parquet("data.parquet")"#,
        ),
        (
            "pl.read_csv('data.csv').lazy()",
            "pl.read_csv",
            "scan_csv",
            "pl.scan_csv('data.csv')",
        ),
        (
            "pl.read_ipc(\n        'events' \".arrow\",\n    ).lazy()",
            "pl.read_ipc",
            "scan_ipc",
            "pl.scan_ipc(\n        'events' \".arrow\",\n    )",
        ),
        (
            "pl.read_ndjson('events.ndjson').lazy()",
            "pl.read_ndjson",
            "scan_ndjson",
            "pl.scan_ndjson('events.ndjson')",
        ),
    ];
    let rules = polars_rules(EAGER_READ_BEFORE_QUERY);
    let path = Path::new("queries.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    assert_eq!(result.diagnostics.len(), cases.len());
    let mut expected = source.to_string();
    for (diagnostic, (highlight, reader, scanner, replacement)) in
        result.diagnostics.iter().zip(cases)
    {
        assert_eq!(&source[diagnostic.range], highlight);
        assert_eq!(diagnostic.evidence.len(), 1);
        assert_eq!(&source[diagnostic.evidence[0].range], reader);
        assert!(diagnostic.message.contains(scanner));
        assert_eq!(
            diagnostic.fix.as_ref().unwrap().applicability(),
            ruff_diagnostics::Applicability::Unsafe
        );
        expected = expected.replace(highlight, replacement);
    }

    let (unchanged, safe_count) = apply_fixes(source, &result.diagnostics, false);
    assert_eq!(safe_count, 0);
    assert_eq!(unchanged, source);
    let (fixed, unsafe_count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(unsafe_count, cases.len());
    assert_eq!(fixed, expected);
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn eager_read_before_query_warns_without_rewriting_aliases_or_trivia() {
    let source = r"import polars as pl
from polars import read_csv as load
from polars import read_ipc
load(source=path).lazy().select('id')
read_ipc('events.arrow').lazy().select('id')
pl.read_ndjson(path).lazy().filter(pl.col('id') > 10)
pl.read_parquet(source='data.parquet').lazy().select('id')
pl.read_ipc('').lazy().select('id')
pl.read_csv(
    'data.csv',  # explain the path
).lazy().select('id')
pl.read_csv('data.csv') \
    .lazy().select('id')
(pl.read_csv('data.csv')).lazy().select('id')
(pl).read_csv('data.csv').lazy().select('id')
";
    let rules = polars_rules(EAGER_READ_BEFORE_QUERY);
    let result = xpx::check_source(source, Path::new("queries.py"), &rules);
    assert!(result.syntax_error.is_none());
    let lines: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            assert!(diagnostic.fix.is_none(), "{diagnostic:?}");
            diagnostic.location.line.get()
        })
        .collect();
    assert_eq!(lines, [4, 5, 6, 7, 8, 9, 12, 14, 15]);
}

#[test]
fn eager_read_before_query_rejects_dynamic_queries_and_unproven_origins() {
    let source = r"import polars as pl
from polars import read_csv as load
import other

pl.scan_parquet(path).select('x')
pl.read_csv(path, use_pyarrow=True).lazy().select('x')
pl.read_csv(*paths).lazy().select('x')
pl.read_csv(**options).lazy().select('x')
pl.read_csv(path=None).lazy().select('x')
pl.read_csv(get_path()).lazy().select('x')
pl.read_csv(path).lazy(**options).select('x')
pl.read_csv(path).lazy().collect()
frame = pl.read_csv(path)
frame.lazy().select('x')
pl.read_csv(path).lazy().select()
pl.read_csv(path).lazy().select('')
pl.read_csv(path).lazy().select('x', '\x2a')
pl.read_csv(path).lazy().select('^x' '.*$')
pl.read_csv(path).lazy().select(x='x')
pl.read_csv(path).lazy().select(*columns)
pl.read_csv(path).lazy().filter(mask)
pl.read_csv(path).lazy().filter(*(pl.col('x') > 1,))
pl.read_csv(path).lazy().filter(pl.col('x') > 1, x=2)
pl.read_csv(path).lazy().filter(pl.col('x') > threshold)
pl.read_csv(path).lazy().filter(pl.col('x') < 1 < 2)
pl.read_csv(path).lazy().filter(pl.col('x') is True)
pl.read_csv(path).lazy().filter(pl.col('x') == None)
pl.read_csv(path).lazy().filter(pl.col('^x$') > 0)
pl.read_csv(path).lazy().filter(other.col('x') > 0)
pl.read_csv(path).lazy().filter(pl.col('x', 'y') > 0)
expr = pl.col('x')
if condition:
    expr = other.col('x')
pl.read_csv(path).lazy().filter(expr > 1)

other.read_csv(path).lazy().select('x')

def shadowed_module(pl):
    return pl.read_csv(path).lazy().select('x')

def shadowed_import(load):
    return load(path).lazy().select('x')

from polars import read_ipc as open_file
if condition:
    from other import read_ipc as open_file
open_file(path).lazy().select('x')
";
    let rules = polars_rules(EAGER_READ_BEFORE_QUERY);
    let path = Path::new("queries.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    let eager_query = "pl.read_csv(path).lazy().select('x')";
    let without_import = xpx::check_source(eager_query, path, &rules);
    assert!(without_import.diagnostics.is_empty());
    let disabled = polars_rules("polars/polars-dataframe-orient");
    let with_import = format!("import polars as pl\n{eager_query}");
    assert!(
        xpx::check_source(&with_import, path, &disabled)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn single_row_materialization_reports_only_literal_single_row_fetches() {
    let source = r#"import polars as pl
from polars import DataFrame as Frame, read_csv as load
frame = pl.read_parquet(path)
frame.to_dicts()[0]["x"]
Frame({"x": [1]}).rows()[-1]
frame.rows(named=True)[+2]
frame.rows(named=False)[1]
load(path).rows()[0]
frame.rows()[True]
frame.rows()[i]
frame.rows()[:2]
frame.rows()[--1]
frame.rows(named=flag)[0]
frame.rows(other=True)[0]
frame.rows(named=True, other=False)[0]
frame.rows(True)[0]
frame.rows(**opts)[0]
frame.to_dicts(*args)[0]
frame.rows()[0] = row
del frame.to_dicts()[1]
frame.row(0)
pl.scan_parquet(path).rows()[0]
pl.read_database(query, conn).rows()[0]
other.rows()[0]
alias = frame
alias.rows()[0]
mixed = pl.DataFrame()
if condition:
    mixed = other
mixed.rows()[0]
def shadowed(pl, frame):
    pl.DataFrame().rows()[0]
    frame.rows()[0]
"#;
    let rules = polars_rules("polars/single-row-materialization");
    let path = Path::new("rows.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[d.range])
        .collect();
    assert_eq!(
        spans,
        [
            "frame.to_dicts()[0]",
            "Frame({\"x\": [1]}).rows()[-1]",
            "frame.rows(named=True)[+2]",
            "frame.rows(named=False)[1]",
            "load(path).rows()[0]"
        ]
    );
    for (diagnostic, named) in result
        .diagnostics
        .iter()
        .zip([true, false, true, false, false])
    {
        assert_eq!(diagnostic.message.contains("named=True"), named);
        assert!(diagnostic.fix.is_none());
    }
    for unsafe_fixes in [false, true] {
        let (output, count) = apply_fixes(source, &result.diagnostics, unsafe_fixes);
        assert_eq!((output.as_str(), count), (source, 0));
        assert!(
            xpx::check_source(&output, path, &rules)
                .syntax_error
                .is_none()
        );
    }
    let disabled = polars_rules("polars/polars-dataframe-orient");
    assert!(
        xpx::check_source(source, path, &disabled)
            .diagnostics
            .is_empty()
    );
    assert!(
        xpx::check_source("pl.DataFrame().rows()[0]", path, &rules)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn single_row_materialization_rejects_rebound_imports() {
    let source = "import polars as pl\nfrom polars import DataFrame as Frame\npl = other\nFrame = other\npl.DataFrame().rows()[0]\nFrame().to_dicts()[0]\n";
    let rules = polars_rules("polars/single-row-materialization");
    let result = xpx::check_source(source, Path::new("rows.py"), &rules);
    assert!(result.syntax_error.is_none() && result.diagnostics.is_empty());
}

#[test]
fn search_sorted_list_target_requires_known_receiver_and_list_literal() {
    let source = r"import polars as pl
from polars import Series as S, col as column
s = S([1])
e = column('x')
s.search_sorted([])
e.search_sorted(element=[2, 4], side='right')
pl.Series([1]).search_sorted([3])
column('x').search_sorted(element=[4])
s.search_sorted([1], element=[2])
s.search_sorted([1], **opts)
s.search_sorted(*args, element=[2])
s.search_sorted((1, 2))
s.search_sorted([x for x in keys])
s.search_sorted(keys)
s.search_sorted(pl.Series([2, 4]))
column('lists').search_sorted(pl.lit([0, 2]))
other.search_sorted([2])
s.head().search_sorted([2])
a = s
a.search_sorted([2])
mixed = S([1])
if condition:
    mixed = other
mixed.search_sorted([2])
def shadowed(pl, S, s):
    pl.Series([1]).search_sorted([2])
    S([1]).search_sorted([2])
    s.search_sorted([2])
";
    let rules = polars_rules("polars/polars-search-sorted-list-target");
    let path = Path::new("search.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    let spans: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| &source[d.range])
        .collect();
    assert_eq!(spans, ["[]", "[2, 4]", "[3]", "[4]"]);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.fix.is_none() && d.message.contains("Polars 2.x"))
    );
    for unsafe_fixes in [false, true] {
        let (output, count) = apply_fixes(source, &result.diagnostics, unsafe_fixes);
        assert_eq!((output.as_str(), count), (source, 0));
        assert!(
            xpx::check_source(&output, path, &rules)
                .syntax_error
                .is_none()
        );
    }
    let disabled = polars_rules("polars/polars-dataframe-orient");
    assert!(
        xpx::check_source(source, path, &disabled)
            .diagnostics
            .is_empty()
    );
    assert!(
        xpx::check_source("pl.Series([1]).search_sorted([2])", path, &rules)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn search_sorted_list_target_rejects_rebound_imports() {
    let source = "import polars as pl\nfrom polars import Series as S\npl = other\nS = other\npl.Series([1]).search_sorted([2])\nS([1]).search_sorted([2])\n";
    let rules = polars_rules("polars/polars-search-sorted-list-target");
    let result = xpx::check_source(source, Path::new("search.py"), &rules);
    assert!(result.syntax_error.is_none() && result.diagnostics.is_empty());
}

#[test]
fn non_scalar_expr_argument_reports_each_bad_slot_in_source_order() {
    let source = r"import polars as pl
from polars import col as c
c('x').head(pl.col('head_n'))
pl.col('x').tail(n=c('tail_n'))
c('x').limit(c('limit_n').head(1))
c('x').top_k(k=c('top_k'))
c('x').bottom_k(c('bottom_k'))
c('x').slice(c('offset_only'), 1)
c('x').slice(0, length=c('length_only'))
c('x').slice(length=c('length_first').head(1), offset=c('offset_second'))
c('x').slice(c('unique_offset'), c('ambiguous'), length=1)
";
    let rules = polars_rules("polars/polars-non-scalar-expr-argument");
    let path = Path::new("slice.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    let expected = [
        ("pl.col('head_n')", "head’s n"),
        ("c('tail_n')", "tail’s n"),
        ("c('limit_n').head(1)", "limit’s n"),
        ("c('top_k')", "top_k’s k"),
        ("c('bottom_k')", "bottom_k’s k"),
        ("c('offset_only')", "slice’s offset"),
        ("c('length_only')", "slice’s length"),
        ("c('length_first').head(1)", "slice’s length"),
        ("c('offset_second')", "slice’s offset"),
        ("c('unique_offset')", "slice’s offset"),
    ];
    assert_eq!(result.diagnostics.len(), expected.len());
    for (diagnostic, (span, slot)) in result.diagnostics.iter().zip(expected) {
        assert_eq!(&source[diagnostic.range], span);
        assert_eq!(diagnostic.severity, xpx::registry::Severity::Warning);
        assert!(
            diagnostic
                .message
                .starts_with("Polars 2.2 requires a scalar")
        );
        assert!(diagnostic.message.contains(slot));
        assert!(diagnostic.fix.is_none());
    }
    for include_unsafe in [false, true] {
        let (output, count) = apply_fixes(source, &result.diagnostics, include_unsafe);
        assert_eq!((output.as_str(), count), (source, 0));
    }
    let disabled = polars_rules("polars/polars-dataframe-orient");
    assert!(
        xpx::check_source(source, path, &disabled)
            .diagnostics
            .is_empty()
    );
}

#[test]
fn non_scalar_expr_argument_requires_direct_columns_and_explicit_slots() {
    let source = r"import polars as pl
from polars import col as c
c('x').head(2)
c('x').slice(0, c('n').first())
c('x').head(c('n').head(1).item())
frame.group_by('g').agg(c('x').head(c('n').first()))
n = c('n')
c('x').limit(n)
c('x').head(c('*'))
c('x').head(c('^n.*$'))
c('x').head(c(''))
c('x').head(c('n', 'm'))
c('x').head(c(pl.Int64))
c('x').head(c(name='n'))
c('x').head(c('n').head(1.0))
c('x').head(c('n').head(True))
c('x').head(c('n').head(n=1))
c('x').head(c('n').head(1, **options))
c('x').alias('y').head(c('n'))
c('*').head(c('n'))
custom.head(c('n'))
pl.Series([1]).head(c('n'))
c('x').head(other.col('n'))
c('x').head(c('n'), n=1)
c('x').tail(n=c('n'), n=1)
c('x').head(c('n'), **options)
c('x').tail(*args, n=c('n'))
c('x').slice(length=c('n'))
def shadowed(c, pl):
    c('x').head(c('n'))
    pl.col('x').head(pl.col('n'))
def shadowed_argument(c):
    pl.col('x').head(c('n'))
";
    let rules = polars_rules("polars/polars-non-scalar-expr-argument");
    let path = Path::new("slice.py");
    for source in [
        source,
        "pl.col('x').head(pl.col('n'))",
        "import polars as pl\nif condition:\n    import other as pl\npl.col('x').head(pl.col('n'))",
    ] {
        let result = xpx::check_source(source, path, &rules);
        assert!(result.syntax_error.is_none());
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }
}
