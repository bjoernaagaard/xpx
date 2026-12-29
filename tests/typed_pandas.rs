#![cfg(feature = "typed")]

use ruff_diagnostics::Applicability::{Safe, Unsafe};
use std::path::Path;
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::RuleSet;
use xpx::types::{check_fixture_hermetic, check_source_hermetic};

const RULES: &[&str] = &[
    "pandas/builtin-on-column",
    "pandas/filter-ladder",
    "pandas/frame-append",
    "pandas/frame-column-write",
    "pandas/merge-without-validate",
    "pandas/nested-step-calls",
    "pandas/no-inplace",
    "pandas/plot-without-plotly-backend",
    "pandas/removed-in-pandas-3",
    "pandas/sort-then-reset-index",
];

fn check(source: &str, versions: &str) -> Vec<Diagnostic> {
    let config = Config::parse_xpx_toml(versions, Path::new("."), None).unwrap();
    let rules = RuleSet::from_selectors(
        &RULES.iter().map(|&s| s.to_owned()).collect::<Vec<_>>(),
        &[],
    )
    .unwrap();
    let result = check_source_hermetic(source, Path::new("analysis.py"), &rules, &config);
    assert!(
        result.io_error.is_none() && result.syntax_error.is_none(),
        "{result:?}"
    );
    for d in &result.diagnostics {
        assert!(
            d.evidence
                .iter()
                .any(|e| matches!(e.fact, Fact::Type(_)) && !source[e.range].is_empty()),
            "{d:?}"
        );
    }
    result.diagnostics
}

fn names(diagnostics: &[Diagnostic]) -> Vec<&'static str> {
    diagnostics.iter().map(|d| d.rule.name).collect()
}

#[test]
fn frame_operations_need_concrete_types_for_safe_edits() {
    let source = r#"
import pandas as pd
import collections
def f(a: pd.DataFrame, b: pd.DataFrame, x):
    s = pd.Series([1, 2])
    n = len(s.unique())
    c = collections.Counter(a["label"])
    values = set(a["label"].values)
    total = min(a["amount"])
    more = a.append(b, ignore_index=True)
    mixed = a.append(x)
    ambiguous = x.append(b)
    labels = a.columns
    extra = labels.append(pd.Index(["total"]))
    for _ in range(2):
        more = a.append(b)
    return n, more
def append_values(values: pd.DataFrame | pd.Series, other: pd.DataFrame):
    return values.append(other)
"#;
    let d = check(source, "");
    assert_eq!(
        names(&d),
        [vec!["builtin-on-column"; 4], vec!["frame-append"; 5]].concat()
    );
    assert_eq!(d[4].evidence.len(), 2);
    let (fixed, count) = apply_fixes(source, &d, false);
    assert_eq!(count, 2, "{fixed}");
    assert!(fixed.contains("s.nunique(dropna=False)"));
    assert!(fixed.contains("pd.concat([a, b], ignore_index=True)"));
    assert!(d[5..].iter().all(|d| d.fix.is_none()));
    let (fixed, _) = apply_fixes(source, &d, true);
    assert!(fixed.contains(r#"a["label"].value_counts()"#));
    assert!(fixed.contains(r#"set(a["label"].unique())"#));
    assert!(fixed.contains(r#"a["amount"].min()"#));
}

#[test]
fn runs_respect_cells_and_parameter_reassignment() {
    let source = r#"
import pandas as pd
def run(rows: pd.DataFrame):
    rows["total"] = rows["price"] * 2
    rows = rows.copy()
    rows["value"] = 1
    return finish(score(clean(pd.DataFrame())))
data = pd.DataFrame()
data["a"] = 1
data["b"] = data["a"] + 1
data["c"] = data["b"] + 2
data = data[data["a"].gt(0)]  # keep the positive rows
data = data.loc[~data["b"].isna()]
data = data[lambda x: x["c"] < 5]
other = pd.DataFrame()
other["a"] = 1
# %%
other["b"] = 2
other["c"] = 3
other = other[other["a"] > 0]
# In[2]:
other = other[other["b"] > 0]
other = other[other["c"] > 0]
"#;
    let d = check(source, "");
    assert_eq!(
        names(&d),
        [
            "frame-column-write",
            "nested-step-calls",
            "frame-column-write",
            "filter-ladder"
        ]
    );
    let (fixed, count) = apply_fixes(source, &d, true);
    assert_eq!(count, 4, "{fixed}");
    assert!(fixed.contains("pd.DataFrame().pipe(clean).pipe(score).pipe(finish)"));
    assert!(fixed.contains("data = data.assign(a="));
    assert!(fixed.contains("data = (data.loc[lambda data:"));
    assert!(fixed.contains("# keep the positive rows"));
    assert!(check(&fixed, "").is_empty());
}

#[test]
fn merge_proofs_stop_at_unknown_column_depth_mutation_and_suppression() {
    let source = r#"
import pandas as pd
from pandas import pivot_table, merge as combine

def validated(left, right):
    right = right.drop_duplicates("id")
    return pd.merge(left, right, on="id", how="left")
def filtered(left, right):
    right = right.drop_duplicates("id")
    right = right[right["amount"] > 0]
    return left.merge(right, on="id", how="left")
def pivoted(left, right):
    right = pivot_table(right, columns=["a","b"])
    assert right["id"].is_unique
    right = right[right["amount"] > 0]
    return left.merge(right, on="id", how="left")
def reassigned(left, right):
    right = right.drop_duplicates("id")
    right.columns = pd.MultiIndex.from_tuples([("id", ""), ("amount", "x")])
    right = right[right["amount"] > 0]
    return left.merge(right, on="id", how="left")
def saved_mask(left, right, other):
    mask = other["amount"] > 0
    right = right.drop_duplicates("id")
    return left.merge(right[mask], on="id", how="left")
def suppressed(left, right, manager):
    with manager:
        right = right.drop_duplicates("id")
    return left.merge(right, on="id", how="left")
def swallowed(left, right):
    try:
        assert right["id"].is_unique
    except AssertionError:
        pass
    return left.merge(right, on="id", how="left")
def cleanup(left, right):
    try:
        if right.duplicated("id").any():
            raise ValueError()
    finally:
        return left.merge(right, on="id", how="left")
def guarded(left, right):
    assert right["id"].is_unique
    return left.merge(right, on="id", how="left")
def local_guards(left, path):
    right = pd.read_csv(path)
    assert right["id"].is_unique
    return combine(left, right, on="id", how="left")
def aggregated(orders, path):
    totals = orders.groupby("id", as_index=False).agg(total=("amount", "sum"))
    regions = pd.read_parquet(path).drop_duplicates("id")
    return totals.merge(regions, on="id")
def overwritten_key(orders, path):
    totals = orders.groupby("id", as_index=False).agg(id=("amount", "sum"))
    regions = pd.read_parquet(path).drop_duplicates("id")
    return combine(totals, regions, on="id")
def intentional(left, right):
    return left.merge(right, how="cross"), pd.merge(left, right, how="right_anti")
"#;
    let d = check(source, "");
    assert_eq!(names(&d), vec!["merge-without-validate"; 8]);
    let lines: Vec<_> = d
        .iter()
        .map(|finding| finding.location.line.get())
        .collect();
    assert_eq!(lines, [11, 16, 21, 25, 29, 35, 41, 56]);
    assert!(d.iter().all(|finding| finding.fix.is_none()));
}

#[test]
fn ownership_and_floor_control_fix_safety_not_matching() {
    let source = r#"
import pandas as pd
def clean(other: pd.DataFrame):
    local = pd.DataFrame({"n": [2,1]})
    local.dropna(inplace=True)
    shared = pd.DataFrame()
    alias = shared
    shared.dropna(inplace=True)
    other.dropna(inplace=True)
    both = another = pd.DataFrame()
    both.dropna(inplace=True)
    return (local.sort_index().reset_index(drop=True),
            local.dropna(subset=["n"],).reset_index(drop=True),
            local.sample(1).reset_index(drop=True),
            local.drop_duplicates().reset_index(drop=True))
"#;
    for (floor, owned, sort) in [
        ("", Unsafe, Unsafe),
        (">=1.5", Unsafe, Unsafe),
        (">=2", Unsafe, Safe),
        (">=3.0rc1", Unsafe, Safe),
        (">=3", Safe, Safe),
    ] {
        let config = if floor.is_empty() {
            String::new()
        } else {
            format!("[library-versions]\npandas='{floor}'")
        };
        let d = check(source, &config);
        let applicability: Vec<_> = d
            .iter()
            .map(|d| d.fix.as_ref().unwrap().applicability())
            .collect();
        assert_eq!(
            applicability,
            [owned, Unsafe, Unsafe, Unsafe, sort, sort, Unsafe, Unsafe],
            "{floor}"
        );
        let (fixed, _) = apply_fixes(source, &d, true);
        assert!(fixed.contains("local = local.dropna()"));
        assert!(fixed.contains("local.sort_index(ignore_index=True)"));
        assert!(check(&fixed, &config).is_empty());
    }
}

#[test]
fn removed_calls_follow_versions_and_preserve_exposed_source() {
    let source = r#"
from __future__ import annotations
import pandas as pd
frame = pd.DataFrame()
a = frame.applymap(str)
b = frame.fillna(limit=2, method="pad")
c = frame.fillna(method="unknown")
d = frame.groupby("k").fillna(method="bfill")
e = f"{frame.iteritems()=}"
f = t"{frame.pad()}"
g: frame.iteritems()
h = f"{pd.read_csv(path, delim_whitespace=True)}"
"#;
    for version in ["<3", "==3.0rc1"] {
        assert!(check(source, &format!("[library-versions]\npandas='{version}'")).is_empty());
    }
    for version in [">=1.4", ">=3.0"] {
        let d = check(
            source,
            &format!("python-version='3.11'\n[library-versions]\npandas='{version}'"),
        );
        assert_eq!(names(&d), vec!["removed-in-pandas-3"; 8]);
        assert_eq!(
            d[0].fix.as_ref().unwrap().applicability(),
            if version == ">=1.4" { Unsafe } else { Safe }
        );
        assert!(d[2].fix.is_none());
        assert_eq!(d[3].fix.as_ref().unwrap().applicability(), Unsafe);
        assert!(d[4..].iter().all(|d| d.fix.is_none()), "{d:?}");
        let (fixed, _) = apply_fixes(source, &d, false);
        assert!(fixed.contains("frame.ffill(limit=2)"));
    }
    let d = check(source, "python-version='3.12'");
    assert_eq!(
        d.last().unwrap().fix.as_ref().unwrap().applicability(),
        Safe
    );
}

#[test]
fn frequency_aliases_depend_on_the_api_and_argument() {
    let source = r#"
import pandas as p
from pandas import date_range as dates
a = dates(freq="2Q-MAR")
b = p.Period("2024", "A-JAN")
c = p.Period("2024", "M")
d = p.to_timedelta(1, unit="U")
e = p.Grouper(offset=" 15 N", freq="BH")
f = p.infer_freq(idx) != "15T"
g = p.DataFrame().asfreq("Q")
h = p.DataFrame().shift(1, "Q-DEC")
i = p.DataFrame().shift(1, "A")
j = p.tseries.frequencies.to_offset("M", is_period=True)
"#;
    let d = check(source, "[library-versions]\npandas='>=3'");
    assert_eq!(d.len(), 8, "{d:?}");
    let (fixed, count) = apply_fixes(source, &d, false);
    assert_eq!(count, 5, "{fixed}");
    for expected in ["2QE-MAR", "Y-JAN", "us", " 15 ns", "bh"] {
        assert!(fixed.contains(expected), "{fixed}");
    }
    let (fixed, count) = apply_fixes(source, &d, true);
    assert_eq!(count, 7);
    assert!(fixed.contains("15min") && fixed.contains("QE-DEC"));
}

#[test]
fn removed_keywords_imports_and_indexes() {
    let source = r#"
import pandas as pd
from pandas.errors import SettingWithCopyWarning
import pandas.util.testing
pd.options.mode.use_inf_as_na = True
a = pd.read_table(verbose=True, filepath_or_buffer=buf)
b = pd.read_table(buf, delimiter=",", delim_whitespace=True)
c = pd.read_csv(buf, squeeze=True, chunksize=4)
d = pd.read_csv(buf, mangle_dupe_cols=True)
e = pd.bdate_range("2000", closed=None)
f = pd.date_range(closed="right", inclusive="left")
g = pd.UInt64Index(data)
h = pd.Float64Index(data=data)
i = pd.DataFrame().as_matrix(["n"])
j = pd.DataFrame().to_excel(encoding="UTF-8", excel_writer=out)
k = pd.DataFrame().to_csv("file", ("|"))
"#;
    let d = check(source, "");
    assert_eq!(names(&d), vec!["removed-in-pandas-3"; 14]);
    let (fixed, count) = apply_fixes(source, &d, true);
    assert_eq!(count, 6, "{fixed}");
    assert!(fixed.contains(r#"pd.Index(data, dtype="uint64")"#));
    assert!(fixed.contains(r#"sep=("|")"#));
    assert_eq!(check(&fixed, "").len(), 8);
}

#[test]
fn no_guessing_types_or_imports() {
    let source = r#"
import pandas as pd
def f(x, a: pd.DataFrame | list, sum, pd):
    a["x"] = 1
    sum(a["x"])
    pd.read_csv(buf, verbose=True)
    pd.merge(x, a)
    x["x"] = 1
    return c(b(g(x)))
def unknown(df):
    return sum(df["x"]), len(df.unique())
"#;
    let d = check(source, "");
    assert_eq!(names(&d), ["builtin-on-column", "builtin-on-column"]);
    assert!(d[0].fix.is_none());
    assert_eq!(d[1].fix.as_ref().unwrap().applicability(), Unsafe);
    assert!(
        d.iter()
            .all(|d| matches!(&d.evidence[0].fact,Fact::Type(ty) if !ty.matched))
    );
}

#[test]
fn plotting_checks_the_whole_file_and_imported_settings() {
    let source = "import pandas as pd\nf = pd.DataFrame()\nf.plot.bar(x='n')\n";
    let d = check(source, "");
    assert_eq!(names(&d), ["plot-without-plotly-backend"]);
    assert!(check(&apply_fixes(source, &d, true).0, "").is_empty());
    for veto in [
        "import seaborn",
        "f.plot.pie()",
        "f.plot.line(ax=ax)",
        "ax = f.plot.bar()",
        "pd.set_option('plotting.backend', 'other')",
    ] {
        assert!(check(&format!("{source}{veto}\n"), "").is_empty(), "{veto}");
    }
    let d = check(
        "from pandas import DataFrame\nf=DataFrame()\nf.plot.line()\n",
        "",
    );
    assert_eq!(d.len(), 1);
    assert!(d[0].fix.is_none());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/curated/samples/plotly");
    let path = root.join("pandas_backend_look.py");
    let source = format!("import pandas_backend\n{source}");
    let rules =
        RuleSet::from_selectors(&["pandas/plot-without-plotly-backend".into()], &[]).unwrap();
    let result = check_fixture_hermetic(
        &source,
        &path,
        &rules,
        &Config::default_with_root(&root),
        Some(&path),
    );
    assert!(
        result.io_error.is_none() && result.diagnostics.is_empty(),
        "{result:?}"
    );
}
