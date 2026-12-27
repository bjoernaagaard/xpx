use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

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
