use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::{RuleSet, Severity};

const IMPORTS: &str = "\
from datetime import datetime, timedelta
import math
import numpy as np
import pandas as pd
from dateutil import parser
";

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("pandas/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

/// Assert that `before` gets one diagnostic whose message has `message`, and that its fix gives
/// `after`.
fn assert_fix(rule: &str, before: &str, after: &str, message: &str) {
    let source = format!("{IMPORTS}{before}\n");
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 1, "{rule}: {before}");
    assert!(
        diagnostics[0].message.contains(message),
        "{rule}: {}",
        diagnostics[0].message
    );
    assert_eq!(apply_fixes(&source, &diagnostics, false).1, 0, "{before}");
    let (fixed, _) = apply_fixes(&source, &diagnostics, true);
    assert_eq!(fixed, format!("{IMPORTS}{after}\n"), "{rule}");
    check(rule, &fixed);
}

/// Assert that `line` is reported once and has no fix.
fn assert_manual(rule: &str, line: &str) {
    let diagnostics = check(rule, &format!("{IMPORTS}{line}\n"));
    assert_eq!(diagnostics.len(), 1, "{rule}: {line}");
    assert!(diagnostics[0].fix.is_none(), "{rule}: {line}");
}

fn assert_clean(rule: &str, line: &str) {
    let diagnostics = check(rule, &format!("{IMPORTS}{line}\n"));
    assert!(diagnostics.is_empty(), "{rule}: {line}");
}

#[test]
fn aggregate_then_merge_back() {
    let rule = "aggregate-then-merge-back";
    let message = "transform returns the group result on every row";
    assert_fix(
        rule,
        r#"result = df.merge(
    df.groupby("region")["load"].sum().rename("total").reset_index(),
    on="region",
    how="left",
    validate="many_to_one",
)"#,
        r#"result = df.assign(total=lambda frame: frame.groupby("region")["load"].transform("sum"))"#,
        message,
    );
    assert_fix(
        rule,
        r#"df.merge(df.groupby(["a", "b"])["x"].mean().reset_index(name="m"), how="left", on=["a", "b"])"#,
        r#"df.assign(m=lambda frame: frame.groupby(["a", "b"])["x"].transform("mean"))"#,
        message,
    );
    assert_fix(
        rule,
        r#"df["k"].map(df.groupby("k")["b"].sum())"#,
        r#"df.groupby("k")["b"].transform("sum")"#,
        message,
    );
    for line in [
        // An inner join, another key, a clashing column name or an unknown option.
        r#"df.merge(df.groupby("k")["b"].sum().rename("t").reset_index(), on="k")"#,
        r#"df.merge(df.groupby("k")["b"].sum().rename("t").reset_index(), on="j", how="left")"#,
        r#"df.merge(df.groupby("k")["b"].sum().reset_index(), on="k", how="left")"#,
        r#"df.merge(df.groupby("k")["b"].sum().rename("t"), on="k", how="left", indicator=True)"#,
        r#"df.merge(df.groupby("k")["b"].sum().rename("class"), on="k", how="left")"#,
        r#"df["j"].map(df.groupby("k")["b"].sum())"#,
        r#"df["k"].map(df.groupby("k")["b"].quantile(0.9))"#,
        "df[\"k\"].map(  # total\n    df.groupby(\"k\")[\"b\"].sum())",
    ] {
        assert_manual(rule, line);
    }
    assert_clean(
        rule,
        r#"df.merge(other.groupby("k")["b"].sum().reset_index(), on="k")"#,
    );
    assert_clean(rule, r#"df["k"].map(other.groupby("k")["b"].sum())"#);
}

#[test]
fn apply_arithmetic() {
    let rule = "apply-arithmetic";
    for (before, after) in [
        (
            r#"scaled = df["load"].apply(lambda value: value * 2 + 1)"#,
            r#"scaled = df["load"] * 2 + 1"#,
        ),
        (r#"df["a"].map(lambda v: -v // 3)"#, r#"-df["a"] // 3"#),
        (
            r#"df["a"].map(lambda v: v * 2).sum()"#,
            r#"(df["a"] * 2).sum()"#,
        ),
        (
            r#"1 - df["a"].map(lambda v: v - 2)"#,
            r#"1 - (df["a"] - 2)"#,
        ),
        (
            r#"(df["a"].map(lambda v: v - 2)) * 3"#,
            r#"(df["a"] - 2) * 3"#,
        ),
        (
            r#"(df["a"] + 1).map(lambda v: v * 2)"#,
            r#"(df["a"] + 1) * 2"#,
        ),
        (
            r#"df["a"].map(lambda v: v * (v + 1))"#,
            r#"df["a"] * (df["a"] + 1)"#,
        ),
        (
            "x = df[\"a\"].map(lambda v: v\n    + 1)",
            "x = (df[\"a\"]\n    + 1)",
        ),
    ] {
        assert_fix(rule, before, after, "Arithmetic per value runs in Python.");
    }
    // The receiver has effects and would run twice, or the lambda ignores its value.
    assert_manual(rule, r#"next(frames)["a"].map(lambda v: v * v)"#);
    assert_manual(rule, r#"df["a"].map(lambda v: 1 + 2)"#);
    assert_manual(rule, "df[\"a\"].map(\n    # double\n    lambda v: v * 2)");
    for line in [
        r#"df["b"].apply(lambda v: v * scale)"#,
        r#"df["b"].apply(lambda v: v & 1)"#,
        r#"df["b"].apply(lambda v: v * 2, by_row=False)"#,
        r#"df["b"].apply(lambda v, w=1: v * 2)"#,
        "[1, 2].map(lambda v: v * 2)",
        r#"df.groupby("k").apply(lambda v: v * 2)"#,
        r#"df["a"].rolling(3).apply(lambda v: v * 2)"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_axis_1() {
    let rule = "apply-axis-1";
    let message = "apply(axis=1) calls a Python function once per row.";
    assert_fix(
        rule,
        r#"total = df.apply(lambda row: row["load"] + row["wind"], axis=1)"#,
        r#"total = df["load"] + df["wind"]"#,
        message,
    );
    assert_fix(
        rule,
        r#"self.df.apply(lambda r: (r["a"] - 1) / -r["b"], axis="columns").mean()"#,
        r#"((self.df["a"] - 1) / -self.df["b"]).mean()"#,
        message,
    );
    for line in [
        "df.apply(score, axis=1)",
        "df.apply(func=score, axis='columns')",
        r#"df.apply(lambda r: r["a"] + offset, axis=1)"#,
        r#"df.apply(lambda r: "%s" % r["a"], axis=1)"#,
        r#"df.apply(lambda r: r["a"] + r["b"], axis=1, raw=True)"#,
        r#"load(x).apply(lambda r: r["a"] + r["b"], axis=1)"#,
        r#"df.agg(lambda r: r["a"], axis=1)"#,
        r#"df.aggregate("_".join, axis="columns")"#,
        "df.transform(lambda r: r, axis=1)",
    ] {
        assert_manual(rule, line);
    }
    let source = format!("{IMPORTS}df.agg(\"_\".join, axis=1)\n");
    assert!(
        check(rule, &source)[0]
            .message
            .starts_with("agg with axis=1")
    );
    for line in [
        r#"df.agg("sum", axis=1)"#,
        "df.apply(score)",
        "df.apply(score, axis=0)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_cast() {
    let rule = "apply-cast";
    for (before, after) in [
        (
            r#"whole = df["load"].apply(int)"#,
            r#"whole = df["load"].astype(int)"#,
        ),
        ("s.map(float)", "s.astype(float)"),
        ("s.apply(lambda v: int(v))", "s.astype(int)"),
    ] {
        assert_fix(rule, before, after, "once per value. Write ");
    }
    for line in [
        "df.apply(int)",
        r#"df["b"].apply(str)"#,
        r#"df["b"].apply(lambda v: int(v, 16))"#,
        r#"df["b"].apply(lambda int: int(int))"#,
        "def f(int): return df[\"b\"].apply(int)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_comparison() {
    let rule = "apply-comparison";
    let comparison = "A comparison per value runs in Python. Write ";
    let membership = "A membership test per value runs in Python. Write ";
    for (before, after, message) in [
        (
            r#"high = df["load"].apply(lambda value: value > 50)"#,
            r#"high = df["load"] > 50"#,
            comparison,
        ),
        (
            r#"df["b"].map(lambda v: v != 0).sum()"#,
            r#"(df["b"] != 0).sum()"#,
            comparison,
        ),
        (
            r#"df[df["b"].map(lambda v: v == limit)]"#,
            r#"df[(df["b"] == limit)]"#,
            comparison,
        ),
        (
            r#"rows = [*df["b"].map(lambda v: v < 0)]"#,
            r#"rows = [*(df["b"] < 0)]"#,
            comparison,
        ),
        (
            r#"df["a"].apply(lambda v: v in wanted)"#,
            r#"df["a"].isin(wanted)"#,
            membership,
        ),
        (
            r#"df["a"].map(lambda v: v not in (1, 2)).sum()"#,
            r#"(~df["a"].isin((1, 2))).sum()"#,
            membership,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df["a"].apply(lambda v: 10 < v < 50)"#,
        r#"df["a"].apply(lambda v: v > len(str(v)))"#,
        r#"df["s"].apply(lambda v: "ta" in v)"#,
        r#"df["k"].apply(lambda v: v in "g1g2")"#,
        r#"df["k"].apply(lambda v: v is None)"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_condition() {
    let rule = "apply-condition";
    let message = "A condition per value runs in Python.";
    for (before, after) in [
        (
            r#"level = df["load"].apply(lambda value: "high" if value > 50 else "low")"#,
            r#"level = pd.Series(np.where(df["load"] > 50, "high", "low"), index=df["load"].index)"#,
        ),
        (
            r#"df["a"].map(lambda v: 1 if np.log(v) + 1 >= 2 else 0)"#,
            r#"pd.Series(np.where(np.log(df["a"]) + 1 >= 2, 1, 0), index=df["a"].index)"#,
        ),
        (
            r#"df["b"].apply(lambda v: min(v, 1.0))"#,
            r#"df["b"].clip(upper=1.0)"#,
        ),
        (
            r#"df["b"].map(lambda v: min(top, v))"#,
            r#"df["b"].clip(upper=top)"#,
        ),
        (
            r#"df["b"].apply(lambda v: max(0, v))"#,
            r#"df["b"].clip(lower=0)"#,
        ),
        (
            r#"df["b"].map(lambda v: max(v, 0))"#,
            r#"df["b"].clip(lower=0)"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df["a"].apply(lambda v: v if v > 0 else 0)"#,
        r#"df["a"].apply(lambda v: 1 if v in wanted else 0)"#,
        r#"df["a"].apply(lambda v: 1 if v else 0)"#,
        // These tests do not work on a whole column.
        r#"df["a"].apply(lambda v: 1 if len(v) > 3 else 0)"#,
        r#"df["a"].apply(lambda v: 1 if 0 < v < 3 else 0)"#,
        r#"df["a"].apply(lambda v: min(v, 1, 2))"#,
        r#"df["a"].apply(lambda v: max(v, key=len))"#,
        // An Index has no `clip` and no `index`.
        "df.index.map(lambda v: min(v, 10))",
        "df.index.map(lambda v: 1 if v > 3 else 0)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "g.apply(lambda x: 1 if x.isnull().all() else 0)",
        r#"df["a"].map(lambda v: min(v, 1, 2))"#,
        r#"df["a"].map(lambda v: min(v, v * 2))"#,
        r#"df["a"].map(lambda v: 1 if v > 0 else 0, na_action="ignore")"#,
        r#"df.groupby("k")["a"].apply(lambda v: max(v, 0))"#,
    ] {
        assert_clean(rule, line);
    }
    // Without an import of NumPy the condition stays manual.
    let source = "import pandas as pd\ns.apply(lambda v: 1 if v > 50 else 0)\n";
    assert!(check(rule, source)[0].fix.is_none());
}

#[test]
fn apply_date_expression() {
    let rule = "apply-date-expression";
    let compares = "This reads a date part and compares it once per value in Python.";
    let computes = "This computes with date parts once per value in Python.";
    for (before, after, message) in [
        (
            r#"weekend = df["time"].apply(lambda time: time.weekday() >= 5)"#,
            r#"weekend = df["time"].dt.weekday >= 5"#,
            compares,
        ),
        (
            r#"df["d"].map(lambda t: t.year == 2023).sum()"#,
            r#"(df["d"].dt.year == 2023).sum()"#,
            compares,
        ),
        (
            r#"df["d"].apply(lambda t: t.month in (12, 1, 2))"#,
            r#"df["d"].dt.month.isin((12, 1, 2))"#,
            compares,
        ),
        (
            r#"df["d"].apply(lambda t: t.hour * 60 + t.minute)"#,
            r#"df["d"].dt.hour * 60 + df["d"].dt.minute"#,
            computes,
        ),
        (
            "df.index.map(lambda t: t.hour < 11)",
            "df.index.hour < 11",
            compares,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df["d"].apply(lambda t: t.isoweekday() > 5)"#,
        r#"df["d"].apply(lambda t: t.month not in (1, 2))"#,
        r#"df["d"].apply(lambda t: t.month in months[t.year])"#,
        r#"df["d"].apply(lambda t: t.day == last_day(t))"#,
        r#"df["d"].apply(lambda t: 8 <= t.hour < 17)"#,
        r#"df["d"].apply(lambda t: t + pd.Timedelta(days=t.day))"#,
        r#"df["d"].apply(lambda t: t.isoweekday() * 2)"#,
        r#"df["d"].apply(lambda t: names[t.month] + "x")"#,
        r#"next(frames)["d"].apply(lambda t: t.hour * 60 + t.minute)"#,
    ] {
        assert_manual(rule, line);
    }
    assert_clean(rule, r#"df["a"].apply(lambda v: limit.year + v)"#);
    assert_clean(rule, r#"df["d"].apply(lambda t: t.year)"#);
}

#[test]
fn apply_date_method() {
    let rule = "apply-date-method";
    for (before, after, message) in [
        (
            r#"hours = df["time"].apply(lambda time: time.floor("h"))"#,
            r#"hours = df["time"].dt.floor("h")"#,
            r#"This calls floor once per value. Write df["time"].dt.floor(...)"#,
        ),
        (
            r#"s.map(lambda t: t.tz_localize("UTC", ambiguous="NaT"))"#,
            r#"s.dt.tz_localize("UTC", ambiguous="NaT")"#,
            "This calls tz_localize once per value.",
        ),
        (
            "s.map(lambda t: t.day_name())",
            "s.dt.day_name()",
            "Write s.dt.day_name(...)",
        ),
        (
            "s.map(lambda t: t.weekday())",
            "s.dt.weekday",
            "Write s.dt.weekday on",
        ),
        (
            "s.apply(lambda t: t.replace(tzinfo=None))",
            "s.dt.tz_localize(None)",
            "This calls replace once per value.",
        ),
        (
            "s.apply(lambda t: t.astimezone(zone))",
            "s.dt.tz_convert(zone)",
            "This calls astimezone once per value.",
        ),
        (
            "s.map(lambda t: t.date())",
            "s.dt.date",
            "or s.dt.normalize() to keep",
        ),
        (
            "s.map(lambda t: t.isocalendar()[1])",
            "s.dt.isocalendar().week",
            "This calls isocalendar once per value.",
        ),
        (
            "s.apply(lambda t: t.isocalendar().week)",
            "s.dt.isocalendar().week",
            "Call s.dt.isocalendar().week.",
        ),
        (
            "s.map(lambda t: t.timestamp()).round()",
            r#"((s - pd.Timestamp("1970-01-01")) / pd.Timedelta("1s")).round()"#,
            "This calls timestamp once per value.",
        ),
        (
            r#"df.index.map(lambda t: t.floor("h"))"#,
            r#"df.index.floor("h")"#,
            "Write df.index.floor(...) on",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "s.map(lambda t: t.toordinal())");
    for line in [
        r#"s.apply(lambda t: t.round("h"))"#,
        "s.apply(lambda t: t.floor(t.freq))",
        "s.apply(lambda t: t.replace(tzinfo=zone))",
        "s.apply(lambda t: t.astimezone(tz=zone))",
        "s.apply(lambda t: t.astimezone(zones[t.year]))",
        "s.apply(lambda t: t.isocalendar()[0])",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_date_part() {
    let rule = "apply-date-part";
    assert_fix(
        rule,
        r#"years = df["time"].apply(lambda time: time.year)"#,
        r#"years = df["time"].dt.year"#,
        r#"Use df["time"].dt.year instead of a Python function per value."#,
    );
    assert_fix(
        rule,
        "(end - start).map(lambda t: t.days)",
        "(end - start).dt.days",
        "Use (end - start).dt.days instead",
    );
    assert_fix(
        rule,
        "df.index.map(lambda t: t.hour)",
        "df.index.hour",
        "Use df.index.hour instead",
    );
    assert_clean(rule, "s.map(lambda t: other.year)");
    assert_clean(rule, "s.map(lambda t: t.microsecond)");
}

#[test]
fn apply_known_function() {
    let rule = "apply-known-function";
    for (before, after, message) in [
        (
            r#"lengths = df["name"].apply(len)"#,
            r#"lengths = df["name"].str.len()"#,
            "in place of len per value.",
        ),
        (
            r#"df["raw"].map(pd.to_datetime)"#,
            r#"pd.to_datetime(df["raw"])"#,
            "pd.to_datetime takes the whole column",
        ),
        (
            r#"df["b"].apply(pd.isna)"#,
            r#"df["b"].isna()"#,
            r#"Use the column method df["b"].isna() in place"#,
        ),
        (
            r#"df["b"].map(pd.notnull)"#,
            r#"df["b"].notnull()"#,
            "column method",
        ),
        (
            r#"df["b"].apply(lambda v: round(v, 2))"#,
            r#"df["b"].round(2)"#,
            "in place of round per value.",
        ),
        (
            r#"df["b"].map(lambda v: round(v, ndigits=n))"#,
            r#"df["b"].round(n)"#,
            "in place of round per value.",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df[["a", "b"]].apply(len)"#,
        r#"df.groupby("k")["a"].apply(len)"#,
        "df.apply(pd.isna)",
        "s.map(len)",
        r#"df["b"].apply(lambda v: round(v))"#,
        r#"df["b"].apply(lambda v: round(v, 2) + 1)"#,
        "def f(pd): return df[\"b\"].apply(pd.isna)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_math_function() {
    let rule = "apply-math-function";
    for (before, after, message) in [
        (
            r#"root = df["wind"].map(np.sqrt)"#,
            r#"root = np.sqrt(df["wind"])"#,
            r#"This calls np.sqrt once per value. Write np.sqrt(df["wind"]) on"#,
        ),
        (
            "s.apply(lambda v: np.log(v))",
            "np.log(s)",
            "This calls np.log once",
        ),
        (
            "s.map(math.sqrt)",
            "np.sqrt(s)",
            "This calls math.sqrt once",
        ),
        (
            "s.apply(lambda v: math.log(v))",
            "np.log(s)",
            "Write np.log(s) on",
        ),
        (
            r#"df["w"].apply(math.floor)"#,
            r#"np.floor(df["w"])"#,
            "math.floor",
        ),
        (
            "s.map(abs)",
            "s.abs()",
            "This calls abs once per value. Write s.abs()",
        ),
        ("s.apply(lambda v: abs(v))", "s.abs()", "Write s.abs() on"),
        (
            r#"df["b"].apply(abs)"#,
            r#"df["b"].abs()"#,
            "This calls abs once",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "df.index.map(abs)");
    for line in [
        r#"df["w"].apply(np.sqrt)"#,
        r#"df[["b", "w"]].apply(abs)"#,
        "df.apply(math.sqrt)",
        r#"df["w"].apply(lambda v: np.log(v) + 1)"#,
        r#"df["w"].map(math.factorial)"#,
        r#"df["w"].map(np.cumsum)"#,
        r#"df["w"].apply(lambda v: math.log(v, 2))"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_math_function_imports_numpy_only_when_the_name_is_free() {
    let rule = "apply-math-function";
    let source = "import math\nimport pandas as pd\ns.map(math.sqrt)\n";
    let (fixed, count) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        "import math\nimport pandas as pd\nimport numpy as np\nnp.sqrt(s)\n"
    );
    let taken = "import math\nimport pandas as pd\nnp = 1\ns.map(math.sqrt)\n";
    assert!(check(rule, taken)[0].fix.is_none());
}

#[test]
fn apply_on_dates() {
    let rule = "apply-on-dates";
    let arithmetic = "Date arithmetic per value runs in Python. Write ";
    for (before, after, message) in [
        (
            r#"next_week = df["time"].apply(lambda time: time + pd.Timedelta(days=7))"#,
            r#"next_week = df["time"] + pd.Timedelta(days=7)"#,
            arithmetic,
        ),
        (
            "s.map(lambda t: t - timedelta(days=1) * 2).max()",
            "(s - timedelta(days=1) * 2).max()",
            arithmetic,
        ),
        (
            "s.map(lambda t: t + pd.offsets.MonthEnd(1))",
            "s + pd.offsets.MonthEnd(1)",
            arithmetic,
        ),
        (
            "s.map(lambda t: t - pd.DateOffset(months=1))",
            "s - pd.DateOffset(months=1)",
            arithmetic,
        ),
        (
            "s.map(lambda t: t.replace(day=1)).dt.year",
            r#"(s - pd.to_timedelta(s.dt.day - 1, unit="D")).dt.year"#,
            "replace per value runs in Python.",
        ),
        (
            r#"s.apply(lambda t: t.strftime("%Y-%m"))"#,
            r#"s.dt.strftime("%Y-%m")"#,
            "strftime per value runs in Python.",
        ),
        (
            r#"df.index.map(lambda t: t.strftime("%Y"))"#,
            r#"df.index.strftime("%Y")"#,
            "strftime per value runs in Python.",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "s.apply(lambda t: t.strftime(formats[t.year]))");
    assert_manual(rule, "next(columns).apply(lambda t: t.replace(day=1))");
    for line in [
        "s.apply(lambda t: t + pd.Timedelta(days=t.day))",
        "s.apply(lambda t: t + offset)",
        "s.apply(lambda t: pd.Timedelta(days=1) + t)",
        "s.apply(lambda t: t * pd.Timedelta(days=1))",
        "s.apply(lambda t: t.replace(day=2))",
        "s.apply(lambda t: t.replace(day=1, hour=0))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_parse_date() {
    let rule = "apply-parse-date";
    let one_text = "This parses one text at a time. Write pd.to_datetime(";
    for (before, after, message) in [
        (
            r#"when = df["raw"].apply(lambda text: datetime.strptime(text, "%Y-%m-%d"))"#,
            r#"when = pd.to_datetime(df["raw"], format="%Y-%m-%d")"#,
            "strptime parses one text at a time.",
        ),
        (
            "s.map(lambda v: pd.to_datetime(v))",
            "pd.to_datetime(s)",
            one_text,
        ),
        (
            "s.apply(lambda v: pd.Timestamp(v))",
            "pd.to_datetime(s)",
            one_text,
        ),
        (
            "s.apply(lambda v: parser.parse(v))",
            "pd.to_datetime(s)",
            one_text,
        ),
        ("s.map(pd.Timestamp)", "pd.to_datetime(s)", one_text),
        ("s.map(parser.parse)", "pd.to_datetime(s)", one_text),
        (
            r#"df["raw"].apply(pd.Timestamp)"#,
            r#"pd.to_datetime(df["raw"])"#,
            one_text,
        ),
        (
            r#"df["raw"].apply(parser.parse)"#,
            r#"pd.to_datetime(df["raw"])"#,
            one_text,
        ),
        (
            "s.map(lambda v: pd.to_datetime(v, format=fmt, utc=True))",
            "pd.to_datetime(s, format=fmt, utc=True)",
            "with the same arguments on the whole column.",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "df.apply(pd.Timestamp)",
        r#"df["raw"].map(pd.to_datetime)"#,
        "s.apply(lambda v: datetime.strptime(v, formats[v]))",
        r#"s.apply(lambda v: pd.to_datetime(v, dayfirst=v.startswith("3")))"#,
        r#"s.apply(lambda v: time.strptime(v, "%Y"))"#,
        "s.apply(lambda v: other.parse(v))",
    ] {
        assert_clean(rule, line);
    }
    let module = "import datetime\nimport pandas as pd\n\
                  s.map(lambda v: datetime.datetime.strptime(v, \"%Y\"))\n";
    assert_eq!(check(rule, module).len(), 1);
}

#[test]
fn apply_recomputes_aggregate() {
    let rule = "apply-recomputes-aggregate";
    for (before, after) in [
        (
            r#"centered = df["load"].apply(lambda value: value - df["load"].mean())"#,
            r#"centered = df["load"] - df["load"].mean()"#,
        ),
        (
            r#"df["b"].map(lambda v: v > df["b"].median()).sum()"#,
            r#"(df["b"] > df["b"].median()).sum()"#,
        ),
        (
            r#"df["b"].map(lambda v: (np.log(v) - df["b"].min()) / v)"#,
            r#"(np.log(df["b"]) - df["b"].min()) / df["b"]"#,
        ),
    ] {
        assert_fix(rule, before, after, "again for every row. Compute it once");
    }
    let source = format!("{IMPORTS}s.map(lambda v: v / df[\"b\"].std() - df[\"c\"].max())\n");
    assert!(
        check(rule, &source)[0]
            .message
            .ends_with(r#"as in s - df["b"].std()."#)
    );
    for line in [
        r#"df["b"].apply(lambda v: 1 if v > df["b"].mean() else 0)"#,
        r#"df["b"].apply(lambda v: v > 0 and v < df["b"].max())"#,
        r#"df["b"].apply(lambda v: 0 < v < df["b"].max())"#,
        r#"df["b"].apply(lambda v: score(v) - df["b"].mean())"#,
        r#"df["b"].apply(lambda v: df["b"].mean())"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.apply(lambda v: v["scores"].mean())"#,
        r#"df["b"].apply(lambda v: v - s.mean())"#,
        r#"df["b"].apply(lambda v: v - df["b"].std(ddof=0))"#,
        r#"df["b"].apply(lambda v: v - df["b"].iloc[0])"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn apply_text_method() {
    let rule = "apply-text-method";
    for (before, after, message) in [
        (
            r#"names = df["name"].map(lambda name: name.upper())"#,
            r#"names = df["name"].str.upper()"#,
            r#"Use df["name"].str.upper(...) instead of a Python function per value."#,
        ),
        (
            r#"s.apply(lambda v: v.replace("_", " "))"#,
            r#"s.str.replace("_", " ")"#,
            "Use s.str.replace(...)",
        ),
        (
            "s.map(lambda v: v.zfill(3))",
            "s.str.zfill(3)",
            "Use s.str.zfill(...)",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"s.map(lambda v: v.split("_"))"#,
        r#"s.map(lambda v: v.replace(v[0], ""))"#,
        "s.map(lambda v: v.replace(day=1))",
        "s.map(lambda v: other.upper())",
        "s.map(str.upper)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn assign_drops_alignment() {
    let rule = "assign-drops-alignment";
    for (before, after) in [
        (
            r#"df["region"] = other["region"].values"#,
            r#"df["region"] = other["region"]"#,
        ),
        (
            r#"df["a"] = other["b"].to_numpy()"#,
            r#"df["a"] = other["b"]"#,
        ),
        (
            r#"df["a"] = other["b"].tolist()"#,
            r#"df["a"] = other["b"]"#,
        ),
        (
            r#"df.loc[:, "a"] = other["b"].values"#,
            r#"df.loc[:, "a"] = other["b"]"#,
        ),
        (
            r#"out = df.assign(x=1, a=other["b"].to_numpy())"#,
            r#"out = df.assign(x=1, a=other["b"])"#,
        ),
    ] {
        assert_fix(rule, before, after, "paired with df by position");
    }
    assert_manual(
        rule,
        "df[\"a\"] = (\n    other[\"b\"]  # sorted\n    .values\n)",
    );
    for line in [
        r#"df["a"] = df["b"].values"#,
        r#"df["a"] = other["b"].values * 2"#,
        r#"df["a"] = other["b"].to_numpy(dtype=float)"#,
        r#"df.loc[mask, "a"] = other["b"].values"#,
        r#"df["a"] = self.other["b"].values"#,
        r#"plot(df, a=other["b"].values)"#,
        r#"df.assign(a=df["b"].values)"#,
        "a = other[\"b\"].values",
        // A dict has no index to pair rows with.
        "out = {}\nout[\"a\"] = other[\"b\"].tolist()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn astype_then_to_numpy() {
    let rule = "astype-then-to-numpy";
    for (before, after) in [
        (
            r#"limit = rows["Economic Maximum"].astype(float).to_numpy()"#,
            r#"limit = rows["Economic Maximum"].to_numpy(dtype=float)"#,
        ),
        (
            r#"s.astype(dtype="float32").to_numpy()"#,
            r#"s.to_numpy(dtype="float32")"#,
        ),
        (
            "x = (\n    (a + b)\n    .astype(np.int64)\n    .to_numpy()\n)",
            "x = (\n    (a + b)\n    .to_numpy(dtype=np.int64)\n)",
        ),
        (
            r#"s.astype("datetime64[ns]").to_numpy()"#,
            r#"s.to_numpy(dtype="datetime64[ns]")"#,
        ),
    ] {
        assert_fix(rule, before, after, "astype builds a Series only");
    }
    for line in [
        // to_numpy raises TypeError for a dtype that NumPy does not have.
        r#"s.astype("Int64").to_numpy()"#,
        r#"s.astype("category").to_numpy()"#,
        r#"s.astype("int64[pyarrow]").to_numpy()"#,
        "s.astype(pd.Int64Dtype()).to_numpy()",
        "x = (s  # load\n    .astype(float).to_numpy())",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "s.astype(str).to_numpy()",
        "s.astype(bytes).to_numpy()",
        r#"s.astype("string[pyarrow]").to_numpy()"#,
        r#"s.astype("U10").to_numpy()"#,
        "s.astype(np.str_).to_numpy()",
        r#"s.astype(pd.StringDtype("pyarrow")).to_numpy()"#,
        r#"df.astype({"a": float}).to_numpy()"#,
        "s.astype(float).to_numpy(copy=True)",
        "s.astype(float, copy=False).to_numpy()",
        "s.to_numpy(dtype=float)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn copy_after_indexing() {
    let rule = "copy-after-indexing";
    for (before, after) in [
        (
            r#"part = df[["load", "wind"]].copy()"#,
            r#"part = df[["load", "wind"]]"#,
        ),
        (r#"df[df["a"] > 5].copy()"#, r#"df[df["a"] > 5]"#),
        ("df[(a & b)].copy()", "df[(a & b)]"),
        ("df[~a].copy()", "df[~a]"),
        (r#"df[df["k"].isin(x)].copy()"#, r#"df[df["k"].isin(x)]"#),
        (r#"df.loc[:, "a"].copy()"#, r#"df.loc[:, "a"]"#),
        ("self.df.iloc[:3].copy()", "self.df.iloc[:3]"),
        (
            "x = (\n    (df[a > 1])\n    .copy()\n)",
            "x = (\n    (df[a > 1])\n)",
        ),
    ] {
        assert_fix(rule, before, after, "Drop .copy()");
    }
    assert_manual(rule, "x = (df[a > 1]  # high\n    .copy())");
    for line in [
        r#"d["a"].copy()"#,
        "values[:3].copy()",
        "df[mask].copy()",
        "df[a > 1].copy(deep=True)",
        "df.at[0, 1].copy()",
        "df[a > 1, b].copy()",
        "df[a + b].copy()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn copy_in_chain() {
    let rule = "copy-in-chain";
    for (before, after, message) in [
        (
            "clean = df.copy().rename(columns=names)",
            "clean = df.rename(columns=names)",
            "rename returns a new frame, so the copy before it",
        ),
        (
            "tidy = df.reset_index(drop=True).copy()",
            "tidy = df.reset_index(drop=True)",
            "reset_index returns a new frame that shares nothing",
        ),
        (
            "df.copy(deep=True).assign(z=1)",
            "df.assign(z=1)",
            "assign returns",
        ),
        (
            r#"df.copy().drop(columns=["s"])"#,
            r#"df.drop(columns=["s"])"#,
            "drop returns a new frame, so the copy before it",
        ),
        (
            r#"df.drop("s", axis=1).copy()"#,
            r#"df.drop("s", axis=1)"#,
            "drop returns a new frame, so the copy after it",
        ),
        (
            r#"df.drop("s", axis="columns").copy()"#,
            r#"df.drop("s", axis="columns")"#,
            "drop returns",
        ),
        (
            "pd.concat([a, b]).copy()",
            "pd.concat([a, b])",
            "concat builds a new frame",
        ),
        (
            "x = (\n    df.copy()\n    .set_index(\"a\")\n)",
            "x = (\n    df\n    .set_index(\"a\")\n)",
            "set_index returns",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "x = (df  # raw\n    .copy().fillna(0))");
    for line in [
        "df.copy()",
        r#"df.sort_values("b").copy()"#,
        "df.copy().pipe(f)",
        "df.drop(index=[0, 1]).copy()",
        r#"df.copy().drop("s", axis=0)"#,
        r#"df.copy(deep=True).drop(columns=["s"])"#,
        "df.rename(columns=names).copy(deep=False)",
        "df.copy().rename(columns=names, inplace=True)",
        "np.concat([a, b]).copy()",
        // A function named copy, whose argument the fix would drop.
        "np.copy(data).astype(float)",
        "import copy\ncopy.copy(df).rename(columns=names)",
        "df.copy().fillna(0, inplace=flag)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn convert_then_drop_zone() {
    let rule = "convert-then-drop-zone";
    let source = |line: &str| format!("{IMPORTS}{line}\n");
    for (before, after) in [
        (
            r#"plain = df["time"].dt.tz_convert("UTC").dt.tz_localize(None)"#,
            r#"plain = df["time"].dt.tz_convert(None)"#,
        ),
        (
            r#"ts.tz_convert("UTC").tz_localize(None)"#,
            "ts.tz_convert(None)",
        ),
        (
            "ts.index.tz_convert('utc').tz_localize(None)",
            "ts.index.tz_convert(None)",
        ),
        (
            "x = (\n    (a + b)\n    .tz_convert(\"UTC\")\n    .tz_localize(None)\n)",
            "x = (\n    (a + b)\n    .tz_convert(None)\n)",
        ),
    ] {
        let source = source(before);
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert!(diagnostics[0].message.contains("in one call. Write"));
        let (fixed, _) = apply_fixes(&source, &diagnostics, false);
        assert_eq!(fixed, format!("{IMPORTS}{after}\n"));
        assert!(check(rule, &fixed).is_empty(), "{before}");
    }
    for line in [
        r#"(ts.tz_convert("UTC")).tz_localize(None)"#,
        "x = (ts.tz_convert(\"UTC\")  # plain\n    .tz_localize(None))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"s.dt.tz_convert("Europe/London").dt.tz_localize(None)"#,
        r#"s.dt.tz_convert("UTC").dt.tz_localize("UTC")"#,
        "s.dt.tz_convert(None)",
        "s.dt.tz_localize(None)",
        // tz_localize without .dt changes the index of the series.
        r#"s.dt.tz_convert("UTC").tz_localize(None)"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn concat_columns_unchecked() {
    let rule = "concat-columns-unchecked";
    for line in [
        "both = pd.concat([left, right], axis=1)",
        r#"both = pd.concat([left, right], axis="columns", sort=True)"#,
        "from pandas import concat\nconcat([left, right], axis=1)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.concat([left, right], axis=1, join="inner")"#,
        r#"pd.concat([left, right], join="outer", axis=1)"#,
        "pd.concat([left, right])",
        "pd.concat([left, right], axis=0)",
        "np.concat([left, right], axis=1)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn concat_then_category() {
    let rule = "concat-then-category";
    for (before, after) in [
        (
            r#"combined = pd.concat(parts).astype("category")"#,
            "combined = pd.concat(parts, union_categories=True)",
        ),
        (
            "(pd.concat((parts), ignore_index=(True),)).astype('category')",
            "(pd.concat((parts), ignore_index=(True), union_categories=True,))",
        ),
        (
            r#"pd.concat((parts)).astype("category")"#,
            "pd.concat((parts), union_categories=True)",
        ),
    ] {
        assert_fix(rule, before, after, "needs pandas 3.1 or later");
    }
    assert_manual(rule, r#"pd.concat(p for p in parts).astype("category")"#);
    for line in [
        r#"pd.concat(parts, union_categories=True).astype("category")"#,
        r#"pd.concat(parts).astype("str")"#,
        r#"pd.concat(parts).astype({"a": "category"})"#,
        r#"merge(parts).astype("category")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn chunked_csv_concat() {
    let rule = "chunked-csv-concat";
    for (before, after) in [
        (
            "df = pd.concat(pd.read_csv(path, chunksize=100_000))",
            "df = pd.read_csv(path)",
        ),
        (
            "df = pd.concat(list(pd.read_csv(path, chunksize=n, iterator=True, sep=\";\")))",
            "df = pd.read_csv(path, sep=\";\")",
        ),
        (
            "df = pd.concat([c for c in pd.read_csv(path, sep=\";\", chunksize=n)], ignore_index=True)",
            "df = pd.read_csv(path, sep=\";\")",
        ),
        (
            "df = pd.concat(\n    pd.read_csv(\n        path,\n        chunksize=n,\n        **options,\n    ),\n)",
            "df = pd.read_csv(path, **options)",
        ),
    ] {
        assert_fix(rule, before, after, "Drop chunksize");
    }
    for line in [
        r#"pd.concat(pd.read_csv(path, chunksize=n), keys=["a"])"#,
        "pd.concat(pd.read_csv(path, chunksize=n), ignore_index=False)",
        "pd.concat(pd.read_csv(path, chunksize=n), ignore_index=True, sort=True)",
        "pd.concat(pd.read_csv(path, chunksize=n,  # rows\n))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "pd.concat([c[c.a > 1] for c in pd.read_csv(path, chunksize=n)])",
        "pd.concat([c for c in pd.read_csv(path, chunksize=n) if len(c)])",
        "pd.concat([pd.read_csv(path)])",
        "pd.concat(pd.read_json(path, chunksize=n))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn compare_to_missing() {
    let rule = "compare-to-missing";
    let never = "A comparison with a missing value is never true.";
    let always = "A comparison with a missing value is always true";
    let text = "astype(str) keeps missing values missing in pandas 3";
    for (before, after, message) in [
        (
            r#"missing = df["load"] == np.nan"#,
            r#"missing = df["load"].isna()"#,
            never,
        ),
        ("(a) != pd.NA", "(a).notna()", always),
        ("a + b == math.nan", "(a + b).isna()", never),
        ("a + b != pd.NaT", "(a + b).notna()", always),
        (r#"f(a) == float("nan")"#, "f(a).isna()", never),
        (
            "x = np.arange(3.0)\nx == np.nan",
            "x = np.arange(3.0)\npd.isna(x)",
            "Write pd.isna(x) instead, which works on a NumPy array",
        ),
        (
            "np.arange(3.0).reshape(3, 1) != np.nan",
            "pd.notna(np.arange(3.0).reshape(3, 1))",
            "Write pd.notna(np",
        ),
        (r#"df["k"].astype(str) == "nan""#, r#"df["k"].isna()"#, text),
        ("a.astype(str) != '<NA>'", "a.notna()", text),
        (
            r#"df[df["b"] == None]"#,
            r#"df[df["b"].isna()]"#,
            "A comparison with None is False",
        ),
        (
            r#"df.loc[a & (df["b"] != None), "a"]"#,
            r#"df.loc[a & (df["b"].notna()), "a"]"#,
            "A comparison with None is True",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "x = (a  # load\n    == np.nan)");
    for line in [
        r#"config["mode"] == None"#,
        "df[a == None]",
        r#"df["b"].isna()"#,
        r#"df["k"] == "nan""#,
        r#"df["k"].astype("str") == "nan""#,
        r#"df["k"].astype(str) == "none""#,
        "a < np.nan",
        "a is np.nan",
        "a == np.nan == b",
        "a == np.inf",
        r#"a == float("inf")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn chained_assignment() {
    let rule = "chained-assignment";
    for (before, after) in [
        (
            r#"df["load"][row] = value"#,
            r#"df.loc[row, "load"] = value"#,
        ),
        (r#"df["a"][1] += 1"#, r#"df.loc[1, "a"] += 1"#),
        (
            r#"self.df["a"][(1, 2)] = 5"#,
            r#"self.df.loc[(1, 2), "a"] = 5"#,
        ),
        (
            r#"df[(df["a"] < 5) | b]["b"] = 1"#,
            r#"df.loc[(df["a"] < 5) | b, "b"] = 1"#,
        ),
        (
            "high = df.a > 90\ndf[high][\"b\"] = 2",
            "high = df.a > 90\ndf.loc[high, \"b\"] = 2",
        ),
        (
            r#"df[col][df["a"].isna()] = 0"#,
            r#"df.loc[df["a"].isna(), col] = 0"#,
        ),
        (
            "def f(df, col):\n    low = ~df.a\n    df[col][low] = 0",
            "def f(df, col):\n    low = ~df.a\n    df.loc[low, col] = 0",
        ),
        (
            r#"df.loc[df["a"] > 50]["b"] = 0"#,
            r#"df.loc[df["a"] > 50, "b"] = 0"#,
        ),
        ("df.b[df.a > 50] = 0", r#"df.loc[df.a > 50, "b"] = 0"#),
        (r#"df["b"].loc[1:3] = 1"#, r#"df.loc[1:3, "b"] = 1"#),
        (r#"df["b"].at[i] = 1"#, r#"df.loc[i, "b"] = 1"#),
        (r#"df["b"].iloc[0] = 7"#, r#"df.loc[df.index[0], "b"] = 7"#),
        (r#"df["b"].iat[0] += 7"#, r#"df.loc[df.index[0], "b"] += 7"#),
    ] {
        assert_fix(rule, before, after, "under copy-on-write, so");
    }
    for line in [
        r#"df.iloc[0]["b"] = 7"#,
        r#"df[["b"]][0] = 7"#,
        r#"df["b"][1:3] = 7"#,
        r#"df[1:3]["b"] = 7"#,
        r#"df["b"][lambda s: s > 1] = 7"#,
        r#"load()["b"].iloc[0] = 7"#,
        "df[  # rows\n    df.a > 1][\"b\"] = 7",
        r#"df["b"].update(other)"#,
        r#"sales_df2["b"].update(other)"#,
        r#"x[["b"]].update(other)"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.loc[i, "a"] = 1"#,
        r#"config["db"]["host"] = "b""#,
        r#"config[key]["host"] = "c""#,
        r#"rows[0]["name"] = "b""#,
        r#"rows[-1]["name"] = "b""#,
        r#"x["a"][key] = {"b": 1}"#,
        r#"x["a"][key] = []"#,
        "grid[0][1] = 5",
        "df[col][row] = 5",
        "self.items[i > 3] = 5",
        "self.items[self.x > 3] = 5",
        "df.values[df.a > 3] = 5",
        "df.b[mask > 1] = 5",
        "x = df[\"a\"][0]",
        "df[\"a\"][0], y = 1, 2",
        "tables = {\"d\": df}\ntables[\"d\"].loc[0] = 0\ntables[\"d\"].iloc[0] = 0\ntables[\"d\"][0] = 5",
        "def f(t: dict[str, pd.DataFrame]):\n    t[\"d\"][0] = 5",
        "from collections.abc import Mapping\ndef f(t: Mapping[str, pd.DataFrame]):\n    t[\"d\"][0] = 5",
        "from collections import defaultdict\nt = defaultdict(list)\nt[\"d\"][0] = 5",
        r#"state["seen"].update(extra)"#,
        r#"x = df["b"].update(other)"#,
        r#"df_state = {}
df_state["seen"].update(extra)"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn concat_in_loop() {
    let rule = "concat-in-loop";
    for (before, after) in [
        (
            "\
out = pd.DataFrame()
for path in paths:
    out = pd.concat([out, pd.read_csv(path)])",
            "\
frames = [pd.read_csv(path) for path in paths]
out = pd.concat(frames)",
        ),
        (
            "\
def f(a, b):
    out = pd.DataFrame()

    for x, y in a, b:
        out = pd.concat([out, g(x, y)], ignore_index=True)
    return out",
            "\
def f(a, b):
    frames = [g(x, y) for x, y in (a, b)]
    out = pd.concat(frames, ignore_index=True)
    return out",
        ),
        (
            "\
out = df.head(0)
for start in (0, 2):
    out = pd.concat([out, df.iloc[start : start + 2]])",
            "\
out = df.head(0)
out = pd.concat([out, *[df.iloc[start : start + 2] for start in (0, 2)]])",
        ),
        (
            "\
frames = load()
out = pd.DataFrame()
for frame in frames:
    out = pd.concat([out, frame])",
            "\
frames = load()
out = pd.DataFrame()
out = pd.concat([out, *[frame for frame in frames]])",
        ),
        (
            "for x in xs if ok else ys:\n    self.out = pd.concat([self.out, x])",
            "self.out = pd.concat([self.out, *[x for x in (xs if ok else ys)]])",
        ),
    ] {
        assert_fix(rule, before, after, "out grows by one concat per pass");
    }
    for line in [
        "for x in xs:\n    out = pd.concat([out, x]).reset_index(drop=True)",
        "for x in xs:\n    out = pd.concat([out, x], keys=[1, 2])",
        "for x in xs:\n    out = pd.concat([x, out])",
        "for x in xs:\n    x = clean(x)\n    out = pd.concat([out, x])",
        "for x in xs:\n    # grow\n    out = pd.concat([out, x])",
        "for x in xs:\n    out = pd.concat([out, x])\nelse:\n    done()",
        "for x in xs:\n    out = pd.concat([out, x])\nprint(x)",
        "for x in xs:\n    if x:\n        out = pd.concat([out, x])",
        "while more():\n    out = pd.concat([out, load()])",
        "for x in xs:\n    out = pd.concat([out, x.drop(\"a\", axis=1)], sort=len(out) > 1, names=n)",
        "from pandas import concat\nfor x in xs:\n    a = out = concat((out, x))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "out = pd.concat([out, x])",
        "for x in xs:\n    out = pd.concat([out, x], axis=1)",
        "for x in xs:\n    panel = pd.concat(x.parts)",
        "for x in xs:\n    out.append(pd.concat([out, x]))",
        "for x in xs:\n    out = np.concat([out, x])",
        "for x in xs:\n    def f(out):\n        out = pd.concat([out, x])",
        "for x in xs:\n    pass\nelse:\n    out = pd.concat([out, x])",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn assign_echo_keywords() {
    let rule = "assign-echo-keywords";
    let message = "passes three or more local variables as name=name keywords";
    assert_fix(
        rule,
        r#"def add_metrics(frame: pd.DataFrame) -> pd.DataFrame:
    net = frame["imports"] - frame["exports"]
    total = frame["imports"] + frame["exports"]
    ratio = frame["imports"] / frame["exports"]
    return frame.assign(net=net, total=total, ratio=ratio)"#,
        r#"def add_metrics(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(
        net=frame["imports"] - frame["exports"],
        total=frame["imports"] + frame["exports"],
        ratio=frame["imports"] / frame["exports"],
    )"#,
        message,
    );
    assert_fix(
        rule,
        r#"def f(frame):
    start(frame)
    a = 1, 2
    b = (
        frame["b"]
        * 2
    )

    c = frame["c"]
    out = frame.assign(
        x=0,
        c=c,  # last
        b=b,
        a=a,
    )
    return out"#,
        r#"def f(frame):
    start(frame)
    out = frame.assign(
        x=0,
        c=frame["c"],  # last
        b=(
        frame["b"]
        * 2
    ),
        a=(1, 2),
    )
    return out"#,
        message,
    );
    for body in [
        // Read twice, assigned twice, not right before the call, or with a comment.
        "a = 1\n    b = a\n    c = 3\n    return df.assign(a=a, b=b, c=c)",
        "a = 1\n    b = 2\n    c = 3\n    return df.assign(a=a, b=b, c=c), a",
        "a = 0\n    a = 1\n    b = 2\n    c = 3\n    return df.assign(a=a, b=b, c=c)",
        "a = 1\n    b = 2\n    c = 3\n    df = g(df)\n    return df.assign(a=a, b=b, c=c)",
        "a = 1\n    b = 2  # two\n    c = 3\n    return df.assign(a=a, b=b, c=c)",
        "a = 1\n    b = 2\n    c = yield\n    return df.assign(a=a, b=b, c=c)",
        "a = 1\n    b = 2\n    c = 3\n    return lambda: df.assign(a=a, b=b, c=c)",
        "return df.assign(a=a, b=b, c=c)",
    ] {
        assert_manual(rule, &format!("def f(df):\n    {body}"));
    }
    assert_manual(rule, "a = 1\nb = 2\nc = 3\ndf.assign(a=a, b=b, c=c)");
    for line in [
        "df.assign(a=a, b=b, c=d)",
        "df.assign(a=a, b=b)",
        "df.assign(**new)",
        "make(a=a, b=b, c=c)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn column_loop_to_long() {
    let rule = "column-loop-to-long";
    for (before, after) in [
        (
            r#"parts = [df[["id", year]].rename(columns={year: "sales"}).assign(year=year) for year in years]
long = pd.concat(parts, ignore_index=True)"#,
            r#"long = df.melt(id_vars="id", value_vars=years, var_name="year", value_name="sales")"#,
        ),
        (
            r#"long = pd.concat([df[["id", "city", y]].rename(columns={y: "n"}).assign(year=y) for y in ["a", "b"]])"#,
            r#"long = df.melt(id_vars=["id", "city"], value_vars=["a", "b"], var_name="year", value_name="n", ignore_index=False)"#,
        ),
        (
            r#"def f(df):
    parts = []
    for y in "a", "b":
        parts.append(df[[y]].rename(columns={y: "n"}).assign(year=y))
    return pd.concat(parts, ignore_index=True)"#,
            r#"def f(df):
    return df.melt(value_vars=("a", "b"), var_name="year", value_name="n")"#,
        ),
    ] {
        assert_fix(rule, before, after, "This builds one frame per column");
    }
    let part = r#"df[["id", y]].rename(columns={y: "n"}).assign(year=y)"#;
    for source in [
        format!("pd.concat([{part} for y in ys], keys=ys)"),
        format!("pd.concat([{part} for y in ys if y])"),
        format!("parts = [{part} for y in ys]\nlong = pd.concat(parts)\nprint(parts)"),
        format!("parts: list = [{part} for y in ys]\nlong = pd.concat(parts, copy=False)"),
        format!("parts = [{part} for y in ys]\ndf = g(df)\nlong = pd.concat(parts)"),
        format!("parts = [{part} for y in ys]  # wide\nlong = pd.concat(parts)"),
        format!("parts = []\nfor y in ys:\n    p = {part}\n    parts.append(p)\npd.concat(parts)"),
        format!("parts = [df]\nfor y in ys:\n    parts.append({part})\npd.concat(parts)"),
        format!("for y in ys:\n    parts.append({part})"),
        r#"pd.concat([df[["id", y]].rename(columns={y: "n"}) for y in ys])"#.to_string(),
        r#"pd.concat([df[y].rename({y: "n"}) for y in ys])"#.to_string(),
    ] {
        assert_manual(rule, &source);
    }
    for source in [
        format!("parts = [{part} for y in ys]"),
        format!("parts = [{part} for y in ys]\nsave(parts)"),
        format!("save([{part} for y in ys])"),
        format!("for y in ys:\n    save({part})"),
        "pd.concat([frame[[\"id\"]] for frame in frames])".to_string(),
        r#"pd.concat([df[["id", y]] for y in ys])"#.to_string(),
        r#"pd.concat([load(y).rename(columns={y: "n"}) for y in ys])"#.to_string(),
    ] {
        assert_clean(rule, &source);
    }
}

#[test]
fn column_loop() {
    let rule = "column-loop";
    let reduces = "This reduces one column of df per pass.";
    let applies = "This applies .shift to one column of df per pass.";
    for (before, after, message) in [
        (
            "for col in cols:\n    df[f\"{col}_lag1\"] = df[col].shift(1)",
            "df[[f\"{col}_lag1\" for col in cols]] = df[list(cols)].shift(1)",
            applies,
        ),
        (
            "def f(df, cols: list[str]):\n    for col in cols:\n        df[col] = df[col].shift(-1)",
            "def f(df, cols: list[str]):\n    df[cols] = df[cols].shift(-1)",
            applies,
        ),
        (
            "for zone in [\"a\", \"b\"]:\n    df[f\"{zone}_mw\"] = raw[f\"{zone} Volume\"].fillna(0.0)",
            "df[[f\"{zone}_mw\" for zone in [\"a\", \"b\"]]] = raw[[f\"{zone} Volume\" for zone in [\"a\", \"b\"]]].fillna(0.0)",
            "This handles one column of raw per pass, with a name built from zone.",
        ),
        (
            "names = [\"a\"]\nmeans = {c: df[c].mean() for c in names}",
            "names = [\"a\"]\nmeans = df[names].mean().to_dict()",
            reduces,
        ),
        (
            "peaks = [df[c].max() for c in df.columns]",
            "peaks = df[list(df.columns)].max().tolist()",
            reduces,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"rows = []
for name in models:
    error = (df[name] - df["published"]).dropna()
    rows.append((name, len(error), error.abs().mean(), error.mean()))"#,
        "for c in cols:\n    print(df[c].dropna().sum())",
        "total = sum(df[c].sum() for c in cols)",
        "x = [df[c].fillna(0) for c in cols]",
        "x = {c: df[c].mean(skipna=False) for c in cols}",
        "x = {c: df[c].mean() for c in cols if c}",
        "x = [df[\"a\"] / df[c] for c in cols]",
        "for a, b in pairs:\n    out[a] = df[f\"{b}_x\"].rolling(3)",
        "for c in cols:\n    df[c + \"_x\"] = df[c].clip(low)",
        "for c in cols:\n    # lag\n    df[f\"{c}_x\"] = df[c].diff()",
        "for c in load():\n    df[f\"{c}_x\"] = df[c].diff()",
        "for c in cols:\n    if c:\n        df[f\"{c}_x\"] = df[c].rank()",
        "for c in cols:\n    df[f\"{c}_x\"] = df[c].fillna(value)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "for i in range(3):\n    total += x[i].sum()",
        "tables = {}\nfor name in names:\n    tables[name].fillna(0)",
        "groups = {}\nfor name in names:\n    groups[f\"{name}_x\"].append(1)",
        "for zone in zones:\n    types[f\"{zone}_mw\"] = \"float64\"",
        "for c in cols:\n    out[f\"{c}_x\"] = df[c].shift(1)",
        "for c in cols:\n    df[c] = df[c].str.strip()",
        "x = [df[c] - other[\"b\"] for c in cols]",
        "x = {df[c].mean() for c in cols}",
        "for row in rows:\n    print(row[\"a\"].sum())",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn csv_round_trip() {
    let rule = "csv-round-trip";
    for (before, after) in [
        (
            "df.to_csv(\"clean.csv\", index=False)\nagain = pd.read_csv(\"clean.csv\")",
            "df.to_parquet(\"clean.parquet\")\nagain = pd.read_parquet(\"clean.parquet\")",
        ),
        (
            "def save(df):\n    df.to_csv('a.csv')\ndef load():\n    return pd.read_csv('a.csv', index_col=0)",
            "def save(df):\n    df.to_parquet('a.parquet')\ndef load():\n    return pd.read_parquet('a.parquet')",
        ),
        (
            "path = FOLDER / \"clean.csv\"\ndf.to_csv(path, index=False)\nx = pd.read_csv(path)\ny = pd.read_csv(path)",
            "path = FOLDER / \"clean.parquet\"\ndf.to_parquet(path)\nx = pd.read_parquet(path)\ny = pd.read_parquet(path)",
        ),
    ] {
        assert_fix(rule, before, after, "which guesses every dtype again");
    }
    for line in [
        // The path has another use, an option has no counterpart, or the index would change.
        "df.to_csv(\"a.csv\", index=False)\npd.read_csv(\"a.csv\")\nupload(\"a.csv\")",
        "path = \"a.csv\"\ndf.to_csv(path, index=False)\npd.read_csv(path)\nupload(path)",
        "df.to_csv(\"a.csv\", index=False, sep=\";\")\npd.read_csv(\"a.csv\", sep=\";\")",
        "df.to_csv(\"a.csv\")\npd.read_csv(\"a.csv\")",
        "df.to_csv(\"a.txt\", index=False)\npd.read_csv(\"a.txt\")",
        "df.to_csv(folder / \"a.csv\", index=False)\npd.read_csv(folder / \"a.csv\")",
        "df[\"a\"].to_csv(\"a.csv\", index=False)\npd.read_csv(\"a.csv\")",
        "def f(df, path):\n    df.to_csv(path, index=False)\n    return pd.read_csv(path)",
        "from pandas import read_csv\ndf.to_csv(\"a.csv\", index=False)\nread_csv(\"a.csv\")",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "df.to_csv(\"a.csv\")",
        "df.to_csv(\"a.csv\")\npd.read_csv(\"b.csv\")",
        "df.to_csv(\"a.csv\", mode=\"a\")\npd.read_csv(\"a.csv\")",
        "df.to_csv(index=False)\npd.read_csv(path)",
        "df.to_csv(None)\npd.read_csv(None)",
        "df.to_csv(path)\ndef load(path):\n    return pd.read_csv(path)",
        "def save(df, path):\n    df.to_csv(path)\ndef load(path):\n    return pd.read_csv(path)",
        "df.to_csv(\"a.csv\")\npl.read_csv(\"a.csv\")",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn date_part_key() {
    let rule = "date-part-key";
    for (before, after) in [
        (
            r#"monthly = df.groupby([df["time"].dt.year, df["time"].dt.month])["load"].sum()"#,
            r#"monthly = df.groupby(pd.Grouper(key="time", freq="MS"))["load"].sum()"#,
        ),
        (
            "df.groupby([df[col].dt.year, df[col].dt.month], sort=False).sum()",
            r#"df.groupby(pd.Grouper(key=col, freq="MS"), sort=False).sum()"#,
        ),
        (
            "ts.groupby([ts.index.year, ts.index.month]).sum()",
            r#"ts.groupby(pd.Grouper(freq="MS")).sum()"#,
        ),
        (
            "self.ts.groupby([\n    self.ts.index.year,\n    self.ts.index.month,\n], sort=False).sum()",
            r#"self.ts.groupby(pd.Grouper(freq="MS"), sort=False).sum()"#,
        ),
    ] {
        assert_fix(rule, before, after, "two keys for one month");
    }
    for line in [
        // The dates come from another object, so the frame has no such key.
        r#"df["load"].groupby([df["time"].dt.year, df["time"].dt.month]).sum()"#,
        "s.groupby([s.dt.year, s.dt.month]).sum()",
        "df.groupby([ts.index.year, ts.index.month], sort=False).sum()",
        r#"df.groupby([df["a", "b"].dt.year, df["a", "b"].dt.month]).sum()"#,
        "ts.groupby([ts.index.year,  # year\n    ts.index.month]).sum()",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.groupby([df["d"].dt.year, df["k"]]).sum()"#,
        r#"df.groupby([df["d"].dt.month, df["d"].dt.year]).sum()"#,
        r#"df.groupby([df["d"].dt.year, df["e"].dt.month]).sum()"#,
        r#"df.groupby([df["d"].dt.year, df["d"].dt.month, df["d"].dt.day]).sum()"#,
        "df.groupby([day.year, day.month]).sum()",
    ] {
        assert_clean(rule, line);
    }

    // The fix imports pandas when the file only has names from it.
    let source = "from pandas import DataFrame\nts.groupby([ts.index.year, ts.index.month])\n";
    let (fixed, _) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(
        fixed,
        "from pandas import DataFrame\nimport pandas as pd\nts.groupby(pd.Grouper(freq=\"MS\"))\n"
    );
}

#[test]
fn date_range_slice() {
    let rule = "date-range-slice";
    let message = "date_range takes inclusive=\"left\", which leaves out the end point. Write ";
    for (before, after) in [
        (
            r#"steps = pd.date_range("2024-03-30", "2024-04-01", freq="15min")[:-1]"#,
            r#"steps = pd.date_range("2024-03-30", "2024-04-01", freq="15min", inclusive="left")"#,
        ),
        (
            "(pd.date_range(start, (end)))[:-1].size",
            r#"(pd.date_range(start, (end), inclusive="left")).size"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "pd.date_range(*bounds)[:-1]",
        "pd.date_range(start, end, **options)[:-1]",
        "pd.date_range(start, end, closed=None)[:-1]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.date_range("2024-03-30", periods=10, freq="15min")[:-1]"#,
        "pd.date_range(start, None, 10)[:-1]",
        "pd.date_range(start, end, inclusive='both')[:-1]",
        "pd.date_range(start, end,)[:-1]",
        "pd.date_range(\n    start,\n    end,  # last\n)[:-1]",
        "pd.date_range(start, end)[1:-1]",
        "pd.date_range(start, end)[:-2]",
        "pd.date_range(start, end)[:-1:2]",
        "other.date_range(start, end)[:-1]",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn date_range_then_localize() {
    let rule = "date-range-then-localize";
    for (before, after) in [
        (
            r#"hours = pd.date_range("2024-10-26", "2024-10-28", freq="h").tz_localize("Europe/Copenhagen")"#,
            r#"hours = pd.date_range("2024-10-26", "2024-10-28", freq="h", tz="Europe/Copenhagen")"#,
        ),
        (
            "(pd.date_range(start, periods=4)).tz_localize(zones[0])",
            "(pd.date_range(start, periods=4, tz=zones[0]))",
        ),
        (
            "x = (\n    pd.date_range(start, end)\n    .tz_localize(zone)\n)",
            "x = (\n    pd.date_range(start, end, tz=zone)\n)",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "tz_localize raises. Write pd.date_range(",
        );
    }
    assert_manual(rule, "pd.date_range(start, **options).tz_localize(zone)");
    assert_manual(rule, "pd.date_range(start, end).tz_localize(zone := 'UTC')");
    for line in [
        "pd.date_range(start, end).tz_localize(None)",
        "pd.date_range(start, end).tz_localize(tz='UTC')",
        "pd.date_range(start, end).tz_localize('UTC', ambiguous='NaT')",
        "pd.date_range(start, end, tz='UTC').tz_localize(zone)",
        "pd.date_range(start, end, None, 'h', 'UTC').tz_localize(zone)",
        "pd.date_range(start, end,).tz_localize(zone)",
        "pd.date_range(start, end).tz_localize(\n    zone  # local\n)",
        "index.tz_localize(zone)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn datetime_unit_check() {
    let rule = "datetime-unit-check";
    let compared = "so this comparison with a nanosecond dtype";
    let tested = "so this test for a nanosecond dtype no longer holds";
    let selected = "so select_dtypes with a nanosecond dtype selects none of them";
    for (before, after, message) in [
        (
            r#"is_time = df["time"].dtype == "datetime64[ns]""#,
            r#"is_time = pd.api.types.is_datetime64_dtype(df["time"])"#,
            compared,
        ),
        (
            r#"times = df.select_dtypes("datetime64[ns]")"#,
            r#"times = df.select_dtypes("datetime64")"#,
            selected,
        ),
        (
            r#"x = [c for c in df if df[c].dtype != np.dtype("<M8[ns]")]"#,
            "x = [c for c in df if not pd.api.types.is_datetime64_dtype(df[c])]",
            compared,
        ),
        (
            r#"utc_col.dtype == "datetime64[ns, UTC]""#,
            r#"(isinstance(utc_col.dtype, pd.DatetimeTZDtype) and str(utc_col.dtype.tz) == "UTC")"#,
            compared,
        ),
        (
            r#"a and series.dtype != "datetime64[ns, UTC]""#,
            r#"a and not (isinstance(series.dtype, pd.DatetimeTZDtype) and str(series.dtype.tz) == "UTC")"#,
            compared,
        ),
        (
            r#"str(df["d"].dtype) == "M8[ns]""#,
            r#"pd.api.types.is_datetime64_dtype(df["d"])"#,
            tested,
        ),
        (
            r#"self.raw_df2.dtype.name != "datetime64[ns]""#,
            "not pd.api.types.is_datetime64_dtype(self.raw_df2)",
            tested,
        ),
        (
            r#"pd.api.types.is_datetime64_ns_dtype(df["d"])"#,
            r#"pd.api.types.is_datetime64_any_dtype(df["d"])"#,
            tested,
        ),
        (
            "from pandas.api.types import is_datetime64_ns_dtype\nis_datetime64_ns_dtype(x)",
            "from pandas.api.types import is_datetime64_ns_dtype\npd.api.types.is_datetime64_any_dtype(x)",
            tested,
        ),
        (
            r#"df.select_dtypes(exclude=["number", 'datetime64[ns, UTC]'])"#,
            r#"df.select_dtypes(exclude=["number", "datetimetz"])"#,
            selected,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df.dtypes == "datetime64[ns]""#,
        r#"df.dtypes != "datetime64[ns, UTC]""#,
        r#"str(df["d"].dtype) == "datetime64[ns, UTC]""#,
        r#"df["d"].dtype.name != "datetime64[ns, UTC]""#,
        r#"next(frames)["d"].dtype == "datetime64[ns, UTC]""#,
        "x = (df[\"d\"].dtype  # time\n    == \"datetime64[ns]\")",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"values.dtype == "datetime64[ns]""#,
        r#"df.index.dtype == "datetime64[ns]""#,
        r#"df.values["d"].dtype == "datetime64[ns]""#,
        r#"df["d"].dtype == "datetime64[us]""#,
        r#"df["d"].dtype in ("datetime64[ns]", "object")"#,
        r#"df.dtypes == np.dtype("datetime64[ns]")"#,
        r#"df.select_dtypes(kinds("datetime64[ns]"))"#,
        "def str(x): return x\nstr(df[\"d\"].dtype) == \"datetime64[ns]\"",
        "def f(s): return s.as_unit(\"ns\")\ndf[\"d\"].dtype == \"datetime64[ns]\"",
        "x = s.astype(\"datetime64[ns]\")\ndf.select_dtypes(\"datetime64[ns]\")",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn day_frequency_with_time_zone() {
    let rule = "day-frequency-with-time-zone";
    let zone = "ts = df.set_index(\"time\").tz_localize(\"Europe/Copenhagen\")\n";
    for (before, after, message) in [
        (
            r#"day_before = ts.shift(freq="D")"#,
            r#"day_before = ts.shift(freq="24h")"#,
            "Write \"24h\" to keep 24 hours.",
        ),
        (
            "ts.shift(1, '1D')",
            r#"ts.shift(1, "24h")"#,
            "Write \"24h\"",
        ),
        (
            r#"ts["b"].pct_change(freq="D")"#,
            r#"ts["b"].pct_change(freq="24h")"#,
            "Write \"24h\"",
        ),
        (
            "ts.index + pd.offsets.Day(1)",
            "ts.index + pd.Timedelta(days=1)",
            "Write ts.index + pd.Timedelta(days=1) to keep 24 hours.",
        ),
        (
            "(ts.index) - pd.tseries.offsets.Day(-n)",
            "(ts.index) - pd.Timedelta(days=-n)",
            "Write (ts.index) - pd.Timedelta(days=-n) to keep 24 hours.",
        ),
        (
            "from pandas.tseries.offsets import Day\nx = t + Day(2)",
            "from pandas.tseries.offsets import Day\nx = t + pd.Timedelta(days=2)",
            "Write t + pd.Timedelta(days=2) to keep 24 hours.",
        ),
    ] {
        assert_fix(
            rule,
            &format!("{zone}{before}"),
            &format!("{zone}{after}"),
            message,
        );
    }
    for line in [
        r#"ts.shift(freq="2D")"#,
        "ts.index - pd.offsets.Day()",
        "ts.index + pd.offsets.Day(n=2)",
        "ts.index + pd.offsets.Day(len(ts))",
        r#"ts.resample("D", offset="6h").sum()"#,
        r#"ts.resample(rule="7D", origin="start").sum()"#,
        r#"ts.groupby(pd.Grouper(freq="D", offset="6h")).sum()"#,
    ] {
        assert_manual(rule, &format!("{zone}{line}"));
    }
    for line in [
        "x = pd.date_range(a, b, tz=zone)",
        "x = pd.to_datetime(raw, utc=True)",
        "def load(tz=None): ...",
        "x = s.dt.tz_convert('UTC')",
    ] {
        assert_manual(rule, &format!("{line}\nts.shift(freq=\"3D\")"));
    }
    for line in [
        r#"ts.shift(freq="24h")"#,
        r#"ts.shift("D")"#,
        r#"by_period.shift(freq="D")"#,
        r#"ts.resample("D").sum()"#,
        r#"ts.resample("D", origin="start_day").sum()"#,
        r#"ts.resample("24h", offset="6h").sum()"#,
        r#"ts.groupby(pd.Grouper("D", freq="h", offset="6h")).sum()"#,
        "ts.index + offsets.Day(1)",
        "ts.index * pd.offsets.Day(1)",
    ] {
        assert_clean(rule, &format!("{zone}{line}"));
    }
    for line in [
        "ts.shift(freq=\"D\")",
        "x = pd.to_datetime(raw, utc=False)  # tz_localize\nts.shift(freq=\"D\")",
        "x = \"tz=UTC\", tz == 1\nts.resample(\"D\", offset=\"6h\")",
    ] {
        assert_clean(rule, line);
    }
}

/// Assert that the fix of `before` gives `after`, and whether it needs `--unsafe-fixes`.
fn assert_fix_safety(rule: &str, before: &str, after: &str, is_safe: bool) {
    let source = format!("{IMPORTS}{before}\n");
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 1, "{rule}: {before}");
    assert_eq!(
        apply_fixes(&source, &diagnostics, false).1,
        usize::from(is_safe),
        "{before}"
    );
    let (fixed, _) = apply_fixes(&source, &diagnostics, true);
    assert_eq!(fixed, format!("{IMPORTS}{after}\n"), "{rule}");
    check(rule, &fixed);
}

#[test]
fn deprecated_in_pandas_3() {
    let rule = "deprecated-in-pandas-3";
    for (before, after) in [
        (
            "now = pd.Timestamp.utcnow()",
            r#"now = pd.Timestamp.now("UTC")"#,
        ),
        (
            "pd.Timestamp.utcfromtimestamp(t)",
            r#"pd.Timestamp.fromtimestamp(t, "UTC")"#,
        ),
        (
            "from pandas import Timestamp\nTimestamp.utcnow().floor('D')",
            "from pandas import Timestamp\nTimestamp.now(\"UTC\").floor('D')",
        ),
        (r#"pd.Timedelta("1H")"#, r#"pd.Timedelta("1h")"#),
        ("pd.to_timedelta('30 S')", "pd.to_timedelta('30 s')"),
        (
            r#"pd.to_timedelta(df["a"], unit="H")"#,
            r#"pd.to_timedelta(df["a"], unit="h")"#,
        ),
        (r#"pd.Timedelta(1, "S")"#, r#"pd.Timedelta(1, "s")"#),
        (
            r#"ts.resample("h", offset="30S").sum()"#,
            r#"ts.resample("h", offset="30s").sum()"#,
        ),
        (
            r#"pd.Grouper(freq="h", offset="1H")"#,
            r#"pd.Grouper(freq="h", offset="1h")"#,
        ),
        (
            "df = pd.DataFrame(data)\ndf.rename(columns={\"a\": \"A\"}, copy=False)",
            "df = pd.DataFrame(data)\ndf.rename(columns={\"a\": \"A\"})",
        ),
        (
            "df = pd.DataFrame(data)\ndf.infer_objects(copy=False)",
            "df = pd.DataFrame(data)\ndf.infer_objects()",
        ),
        ("pd.concat([a, b], copy=False)", "pd.concat([a, b])"),
        (
            "from pandas import concat\nconcat(copy=False, objs=x)",
            "from pandas import concat\nconcat(objs=x)",
        ),
    ] {
        assert_fix_safety(rule, before, after, true);
    }
    for (before, after) in [
        (
            r#"df.rename(columns={"a": "A"}, copy=False)"#,
            r#"df.rename(columns={"a": "A"})"#,
        ),
        ("df.infer_objects(copy=False)", "df.infer_objects()"),
        (
            r#"df["a"].astype(int, copy=False)"#,
            r#"df["a"].astype(int)"#,
        ),
        (
            "raw_df.astype(copy=False, dtype=int)",
            "raw_df.astype(dtype=int)",
        ),
        (
            "pd.set_option(\"mode.copy_on_write\", True)\nx = 1",
            "x = 1",
        ),
        (
            "pd.options.mode.copy_on_write = True  # for speed\nx = 1",
            "  # for speed\nx = 1",
        ),
        (
            "def f():\n    pd.set_option('mode.copy_on_write', True)\n    return 1",
            "def f():\n    return 1",
        ),
        (
            "if on:\n    pd.set_option('mode.copy_on_write', True)",
            "if on:\n    pass",
        ),
        (
            "if on: pd.set_option('mode.copy_on_write', True); x = 1",
            "if on: pass; x = 1",
        ),
    ] {
        assert_fix_safety(rule, before, after, false);
    }

    // One pass changes both options, so the block keeps a statement.
    let option = "    pd.set_option(\"mode.copy_on_write\", True)\n";
    let source = format!("{IMPORTS}def f():\n{option}{option}");
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(
        apply_fixes(&source, &diagnostics, true).0,
        format!("{IMPORTS}def f():\n    pass\n    pass\n")
    );

    for line in [
        "pd.Timestamp.utcfromtimestamp(ts=0)",
        "pd.Timestamp.utcfromtimestamp(\n    0  # start\n)",
        "df.rename(columns=names,  # new\n    copy=False)",
        "pd.set_option(\n    # on\n    \"mode.copy_on_write\", True)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "datetime.utcnow()",
        "pd.Timestamp.now()",
        r#"pd.Timedelta("1h")"#,
        r#"pd.Timedelta("1D")"#,
        r#"pd.Timedelta("H")"#,
        r#"pd.Timedelta(1, unit="min")"#,
        r#"Timedelta("1H")"#,
        r#"ts.resample("1H")"#,
        r#"df["a"].to_numpy(copy=False)"#,
        "values.astype(int, copy=False)",
        "np.arange(3).astype(int, copy=False)",
        r#"self.arrays["a"].astype(int, copy=False)"#,
        "df.rename(columns=names)",
        "xr.concat(parts, copy=False)",
        r#"pd.set_option("display.max_rows", 100)"#,
        r#"pd.get_option("mode.copy_on_write")"#,
        "options.mode.copy_on_write = True",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn divide_by_shift() {
    let rule = "divide-by-shift";
    let message = "is the change from the earlier row as a share of it. Write ";
    for (before, after) in [
        (
            r#"change = df["load"] / df["load"].shift(96) - 1"#,
            r#"change = df["load"].pct_change(96)"#,
        ),
        ("s / s.shift() - 1", "s.pct_change()"),
        ("-(s / s.shift(n) - 1).abs()", "-(s.pct_change(n)).abs()"),
        (
            "((a + b) - (a + b).shift(2)) / (a + b).shift(2) * 100",
            "(a + b).pct_change(2) * 100",
        ),
        (
            "x = (\n    s\n    / s.shift(1)\n    - 1\n)",
            "x = (\n    s.pct_change(1)\n)",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "x = (s / s.shift()  # ratio\n    - 1)");
    for line in [
        "s / t.shift() - 1",
        "s / s.shift() - 2",
        "s / s.shift() + 1",
        "s / s.shift(fill_value=1) - 1",
        "s / s.shift(-1) - 1",
        "s / s.diff() - 1",
        "(s - s.shift(1)) / s.shift(2)",
        "2 * s / s.shift() - 1",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn empty_guard() {
    let rule = "empty-guard";
    let message = "is nan for an empty Series already, with no error and no warning.";
    for (before, after) in [
        (
            r#"share = (capped["upper"] < LOW_PRICE).mean() if len(capped) else float("nan")"#,
            r#"share = (capped["upper"] < LOW_PRICE).mean()"#,
        ),
        (
            r#"float(df["a"].quantile(0.9)) if len(df) > 0 else np.nan"#,
            r#"float(df["a"].quantile(0.9))"#,
        ),
        (
            r#"x = 1 + (df["a"].dropna().max() if not df.empty else math.nan)"#,
            r#"x = 1 + (df["a"].dropna().max())"#,
        ),
        (
            "x = (\n    df[\"a\"]\n    .std()) if df.size else pd.NA",
            "x = (\n    df[\"a\"]\n    .std())",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(
        rule,
        "x = (\n    df[\"a\"].min()  # lowest\n    if len(df)\n    else np.nan\n)",
    );
    for line in [
        r#"df["a"].sum() if len(df) else float("nan")"#,
        r#"df["a"].mean() if len(df) else 0.0"#,
        r#"df["a"].mean() if ready else np.nan"#,
        r#"df["a"].mean() if len(df) > 1 else np.nan"#,
        r#"df["a"].mean() if df.empty else np.nan"#,
        r#"np.mean(df["a"]) if len(df) else np.nan"#,
        r#"df["a"].to_numpy().mean() if len(df) else np.nan"#,
        "values.mean() if len(values) else np.nan",
        "def len(x): ...\ndf[\"a\"].mean() if len(df) else np.nan",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn enumerate_map_encoding() {
    let rule = "enumerate-map-encoding";
    for (before, after) in [
        (
            r#"codes = df["region"].map({name: code for code, name in enumerate(df["region"].unique())})"#,
            r#"codes = pd.factorize(df["region"])[0]"#,
        ),
        (
            "s.replace({v: i for i, v in enumerate(s.unique())})",
            "pd.factorize(s)[0]",
        ),
        (
            "s.map({v: i for i, v in enumerate(sorted(s.unique()))})",
            "pd.factorize(s, sort=True)[0]",
        ),
        (
            "s.map(dict(zip(s.unique(), range(len(s)))))",
            "pd.factorize(s)[0]",
        ),
        (
            "s.map(dict(zip(s.unique(), range(9), strict=False))).max()",
            "pd.factorize(s)[0].max()",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "This builds a dict of codes and looks every value up in it. Write pd.factorize(",
        );
    }
    assert_manual(
        rule,
        "s.map({  # codes\n    v: i for i, v in enumerate(s.unique())})",
    );
    for line in [
        "s.map({v: i for i, v in enumerate(t.unique())})",
        "s.map({i: v for i, v in enumerate(s.unique())})",
        "s.map({v: i for i, v in enumerate(s.unique(), 1)})",
        "s.map({v: i for i, v in enumerate(s.unique()) if v})",
        "s.map({v: i + 1 for i, v in enumerate(s.unique())})",
        "s.map(dict(zip(s.unique(), range(1, 9))))",
        "s.map(dict(zip(s.unique(), names)))",
        "s.map(codes)",
        "s.map({\"a\": 0})",
        "def enumerate(x): ...\ns.map({v: i for i, v in enumerate(s.unique())})",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn epoch_from_int_cast() {
    let rule = "epoch-from-int-cast";
    let cast = "this cast no longer gives nanoseconds";
    let counts = "this no longer counts nanoseconds";
    for (before, after, message) in [
        (
            r#"seconds = df["time"].astype("int64") // 10**9"#,
            r#"seconds = (df["time"] - pd.Timestamp("1970-01-01")) // pd.Timedelta("1s")"#,
            cast,
        ),
        (
            "s.astype(int) / 1e6 + 1",
            r#"(s - pd.Timestamp("1970-01-01")) / pd.Timedelta("1ms") + 1"#,
            cast,
        ),
        (
            "s.view(np.int64) // 1_000_000_000",
            r#"(s - pd.Timestamp("1970-01-01")) // pd.Timedelta("1s")"#,
            cast,
        ),
        (
            "index.asi8 // 10**3",
            r#"(index - pd.Timestamp("1970-01-01")) // pd.Timedelta("1us")"#,
            counts,
        ),
        (
            r#"df["d"].values.astype("float64") / 1e9"#,
            r#"(df["d"] - pd.Timestamp("1970-01-01")) / pd.Timedelta("1s")"#,
            counts,
        ),
        (
            "x = (\n    s.dt.floor(\"h\")\n    .astype(\"i8\")\n    # seconds\n    // 10**9\n)",
            "x = (\n    (s.dt.floor(\"h\") - pd.Timestamp(\"1970-01-01\"))\n    # seconds\n    // pd.Timedelta(\"1s\")\n)",
            cast,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(
        rule,
        r#"(df["end"] - df["start"]).astype("int64") // 10**9"#,
    );
    assert_manual(rule, "x = (s  # dates\n    .astype(int) // 10**9)");
    for line in [
        r#"df["a"].astype("int64") // 10"#,
        r#"df["a"].astype("int64") // 10**3"#,
        r#"df["a"].astype("int64") * 10**9"#,
        r#"df["a"].astype("int32") // 10**9"#,
        r#"df["a"].astype("float64") / 1e9"#,
        r#"df["a"].astype("int64", copy=False) // 10**9"#,
        "index.asi8 // 60",
        "def int(x): ...\ns.astype(int) // 10**9",
    ] {
        assert_clean(rule, line);
    }

    let source = "from pandas import Timestamp\nx = s.astype(int) // 10**9\n";
    let (fixed, _) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(
        fixed,
        "from pandas import Timestamp\nimport pandas as pd\nx = (s - Timestamp(\"1970-01-01\")) // pd.Timedelta(\"1s\")\n"
    );
}

#[test]
fn filter_items() {
    let rule = "filter-items";
    for (before, after) in [
        (
            "selected = df.filter(items=output_columns)",
            "selected = df[output_columns]",
        ),
        (
            "x = (df.dropna()).filter(items=[\n    \"a\",\n    \"b\",\n]).sum()",
            "x = (df.dropna())[[\n    \"a\",\n    \"b\",\n]].sum()",
        ),
    ] {
        assert_fix(rule, before, after, "which raises on a missing name.");
    }
    for line in [
        r#"df.filter(items=("a", "b"))"#,
        r#"df.filter(items={"a", "b"})"#,
        "names = (\"a\", \"b\")\ndf.filter(items=names)",
        "df.filter(  # names\n    items=names)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.filter(like="a")"#,
        "df.filter(items=[0, 1], axis=0)",
        "df.filter(names)",
        "df.filter(**options)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn filter_before_frame() {
    let rule = "filter-before-frame";
    for (before, after) in [
        (
            r#"frame = pd.DataFrame([row[1:] for row in rows if row[0] == "D"], columns=names)"#,
            "frame = pd.DataFrame(rows)\nframe = frame[frame[0] == \"D\"].drop(columns=0).set_axis(names, axis=1)",
        ),
        (
            "def f(rows):\n    out = pd.DataFrame([r for r in rows if r[2] > low], columns=[\"a\", \"b\", \"c\"])",
            "def f(rows):\n    out = pd.DataFrame(rows)\n    out = out[out[2] > low].set_axis([\"a\", \"b\", \"c\"], axis=1)",
        ),
        (
            r#"buys = pd.DataFrame([r for r in load(path) if r["side"] != "sell"])"#,
            "buys = pd.DataFrame(load(path))\nbuys = buys[buys[\"side\"] != \"sell\"]",
        ),
    ] {
        assert_fix(rule, before, after, "This tests every record in Python");
    }
    for line in [
        r#"x = pd.DataFrame([r[1:] for r in rows if r[0] == "D"])"#,
        "print(pd.DataFrame([r for r in rows if r[0] == 1]))",
        "x = pd.DataFrame([r for r in rows if r[0]])",
        "x = pd.DataFrame([r for r in rows if r[0] in kinds])",
        "x = pd.DataFrame([r for r in rows if r[0] == r[1]])",
        "x = pd.DataFrame([r for r in rows if r[0] == 1 if r[1] == 2])",
        "x = pd.DataFrame([r for part in parts for r in part if r[0] == 1])",
        "x = pd.DataFrame([clean(r) for r in rows if r[0] == 1])",
        r#"x = pd.DataFrame([r for r in rows if r["a"] == 1], columns=["b"])"#,
        "x = pd.DataFrame([r for r in rows if r[0] == 1], dtype=float)",
        "x = pd.DataFrame([r for r in rows if r[0] == len(x)])",
        "if on: x = pd.DataFrame([r for r in rows if r[0] == 1])",
        "x = pd.DataFrame([\n    # buys\n    r for r in rows if r[0] == 1])",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "pd.DataFrame([r for r in rows])",
        "pd.DataFrame(rows)",
        "pd.DataFrame(load([r for r in rows if r]))",
        "pd.Series([r for r in rows if r])",
        "pd.DataFrame(rows, columns=[c for c in names if c])",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn frame_growth_in_loop() {
    let rule = "frame-growth-in-loop";
    let empty = "out = pd.DataFrame(columns=output_columns)\n";
    for (before, after) in [
        (
            "for row in rows:\n    out.loc[len(out)] = row",
            "out = pd.DataFrame(rows, columns=output_columns)",
        ),
        (
            "for a, b in zip(x, y):\n    out.loc[len(out)] = [a, b]",
            "out = pd.DataFrame([[a, b] for a, b in zip(x, y)], columns=output_columns)",
        ),
        (
            "for a in x:\n    out.loc[len(out)] = a, 1",
            "out = pd.DataFrame([(a, 1) for a in x], columns=output_columns)",
        ),
    ] {
        assert_fix(
            rule,
            &format!("{empty}{before}"),
            after,
            "Adding one row at a time copies the frame each time.",
        );
    }
    for line in [
        "for row in rows:\n    out.loc[len(out)] = row",
        "out = pd.DataFrame(columns=names, dtype=float)\nfor row in rows:\n    out.loc[len(out)] = row",
        "out = load()\nfor row in rows:\n    out.loc[len(out)] = row",
        "while rows:\n    out.loc[len(out)] = rows.pop()",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "for row in rows:\n    out.loc[len(out)] = clean(row)",
        "for row in rows:\n    out.loc[len(out)] = [row, len(out)]",
        "for row in rows:\n    if row:\n        out.loc[len(out)] = row",
        "for row in rows:\n    out.loc[len(out)] = row\n    count += 1",
        "for row in rows:\n    out.loc[len(out)] = row\nprint(row)",
        "for row in rows:\n    # add\n    out.loc[len(out)] = row",
        "for row in rows:\n    out.loc[len(out)] = row\nelse:\n    done()",
    ] {
        assert_manual(rule, &format!("{empty}{line}"));
    }
    for line in [
        "out.loc[len(out)] = row",
        "for row in rows:\n    out.loc[len(rows)] = row",
        "for row in rows:\n    out.iloc[len(out)] = row",
        "for row in rows:\n    out.loc[len(out), \"a\"] = row",
        "for row in rows:\n    def f():\n        out.loc[len(out)] = row",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn frame_rebuilt_from_columns() {
    let rule = "frame-rebuilt-from-columns";
    for (before, after) in [
        (
            r#"lots = pd.DataFrame(
    {
        "lot": raw["Auction Lot ID"],
        "side": raw["Buy Sell"].str.lower(),
        "cleared_mw": raw["Cleared Volume"],
    }
)"#,
            r#"NAMES = {"Auction Lot ID": "lot", "Buy Sell": "side", "Cleared Volume": "cleared_mw"}

lots = raw.rename(columns=NAMES)[list(NAMES.values())]
lots = lots.assign(side=lots["side"].str.lower())"#,
        ),
        (
            "def f(df):\n    return pd.DataFrame({\"a\": df[\"x\"], \"b\": df[\"y\"], \"c\": df[\"z\"]})",
            "def f(df):\n    names = {\"x\": \"a\", \"y\": \"b\", \"z\": \"c\"}\n    return df.rename(columns=names)[list(names.values())]",
        ),
        (
            "def f(df):\n    df = pd.DataFrame({\"a\": df[\"x\"] / df[\"x\"].max(), \"b\": df[\"y\"], \"c\": df[\"z\"] + 1})",
            "def f(df):\n    names = {\"x\": \"a\", \"y\": \"b\", \"z\": \"c\"}\n    df = df.rename(columns=names)[list(names.values())]\n    df = df.assign(a=df[\"a\"] / df[\"a\"].max(), c=df[\"c\"] + 1)",
        ),
    ] {
        assert_fix(rule, before, after, "one at a time. Use ");
    }
    for line in [
        r#"x = pd.DataFrame({"a": r["x"], "b": r["y"], "c": r["z"], "day": 1})"#,
        r#"x = pd.DataFrame({"a": r["x"], "b": r["x"], "c": r["z"]})"#,
        r#"x = pd.DataFrame({"a": r["x"] + r["y"], "b": r["y"], "c": r["z"]})"#,
        r#"x = pd.DataFrame({"a": r["x"] + len(r), "b": r["y"], "c": r["z"]})"#,
        r#"x = pd.DataFrame({"a": r["x"], "b": r["y"], "c": r["z"]}, index=index)"#,
        r#"x = pd.DataFrame({"a b": r["x"] + 1, "b": r["y"], "c": r["z"]})"#,
        r#"x = pd.DataFrame({"a": r["x"] + x, "b": r["y"], "c": r["z"]})"#,
        r#"x = pd.DataFrame({"a": r[key], "b": r["y"], "c": r["z"]})"#,
        r#"print(pd.DataFrame({"a": r["x"], "b": r["y"], "c": r["z"]}))"#,
        "NAMES = 1\nx = pd.DataFrame({\"a\": r[\"x\"], \"b\": r[\"y\"], \"c\": r[\"z\"]})",
        "x = pd.DataFrame({\n    \"a\": r[\"x\"],  # first\n    \"b\": r[\"y\"],\n    \"c\": r[\"z\"],\n})",
        "def f(r):\n    return pd.DataFrame({\"a\": r[\"x\"] + 1, \"b\": r[\"y\"], \"c\": r[\"z\"]})",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.DataFrame({"a": df["x"], "b": df["y"], "day": 1})"#,
        r#"pd.DataFrame({"a": df["x"], "b": df["y"], "c": other["z"]})"#,
        r#"pd.DataFrame({"a": df["x"] + df["y"] + df["z"], "b": 1, "c": 2})"#,
        r#"pd.DataFrame({"a": point[0], "b": point[1], "c": point[2]})"#,
        r#"pd.DataFrame({"a": m[:, 0], "b": m[:, 1], "c": m[:, 2]})"#,
        r#"pd.DataFrame({**x, "a": df["x"], "b": df["y"]})"#,
        r#"dict({"a": df["x"], "b": df["y"], "c": df["z"]})"#,
        "data = {}\npd.DataFrame({\"a\": data[\"x\"], \"b\": data[\"y\"], \"c\": data[\"z\"]})",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_apply() {
    let rule = "groupby-apply";
    for (before, after) in [
        (
            r#"totals = df.groupby("region")["load"].apply(lambda group: group.sum())"#,
            r#"totals = df.groupby("region")["load"].sum()"#,
        ),
        (
            r#"df.groupby("k").apply(lambda g: g["a"].mean()).max()"#,
            r#"df.groupby("k")["a"].mean().max()"#,
        ),
        (
            r#"df.groupby("k").resample("D").apply(lambda g: g.count())"#,
            r#"df.groupby("k").resample("D").count()"#,
        ),
    ] {
        assert_fix(rule, before, after, "groupby.apply runs a Python function");
    }
    for line in [
        r#"df.groupby("k").apply(lambda g: g.loc[g["b"].idxmax()])"#,
        r#"df.groupby("k").apply(lambda g: g.name + str(len(g)))"#,
        r#"df.groupby("k").apply(lambda g: g.sum(), include_groups=False)"#,
        r#"df.groupby("k").apply(lambda g: g["a"].std(ddof=0))"#,
        r#"df.groupby("k").apply(lambda g: g[["a", "b"]].sum())"#,
        r#"df.groupby("k")["a"].apply(lambda v: v["b"].sum())"#,
        r#"df.groupby("k").a.apply(lambda v, w: v * w, 2)"#,
        "x = (\n    df.groupby(\"k\")  # by key\n    .apply(lambda g: g.size())\n)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.groupby("k").apply(summary)"#,
        r#"df.groupby("k").apply(lambda g: g.sort_values("a"))"#,
        r#"df.groupby("k").apply(lambda g: g["a"].tolist())"#,
        r#"df.groupby("k")["s"].apply(lambda v: ", ".join(v))"#,
        r#"df.groupby("k").sum().apply(lambda column: column.max())"#,
        r#"df.groupby("k")["a"].rolling(3).apply(lambda v: v.mean())"#,
        "df.apply(lambda column: column.sum())",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn audit2_pandas_regressions() {
    // (1) apply-date-method keeps `import pandas as pd` when only `Timestamp` is imported.
    let src = "from pandas import Timestamp\ns.map(lambda t: t.timestamp())\n";
    let rules = RuleSet::from_selectors(&["pandas/apply-date-method".to_string()], &[]).unwrap();
    let result = xpx::check_source(src, Path::new("example.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(src, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("import pandas as pd\n"));
    assert!(fixed.contains("pd.Timedelta(\"1s\")"));

    // (2) concat-in-loop withholds fix when kwargs reference loop target or side effect.
    assert_manual(
        "concat-in-loop",
        "for frame, flag in batches:\n    out = pd.concat([out, frame], ignore_index=flag)",
    );

    // (3) copy-in-chain ignores **opts on inplace-capable methods and non-literal deep=.
    assert_clean("copy-in-chain", "df.copy().rename(columns=names, **opts)");
    assert_clean(
        "copy-in-chain",
        "df.copy(deep=compute_flag()).rename(columns=names)",
    );

    // (4) csv-round-trip skips non-path dict subscripts and nested defs.
    assert_manual(
        "csv-round-trip",
        "def f(df, config):\n    path = config[\"clean.csv\"]\n    df.to_csv(path, index=False)\n    return pd.read_csv(path)",
    );
    assert_clean(
        "csv-round-trip",
        "def f(df, path):\n    df.to_csv(path, index=False)\n    def inner():\n        return pd.read_csv(path)",
    );

    // (5) Parenthesized receivers and callables produce valid syntax or withhold suffix deletion.
    assert_fix(
        "apply-axis-1",
        "df.apply(lambda r: (r)[\"a\"] + 1, axis=1)",
        "df[\"a\"] + 1",
        "apply(axis=1)",
    );
    assert_manual("copy-after-indexing", "(df.loc[:, \"a\"].copy)()");
    assert_fix(
        "aggregate-then-merge-back",
        "(a + b)[\"k\"].map((a + b).groupby(\"k\")[\"v\"].sum())",
        "(a + b).groupby(\"k\")[\"v\"].transform(\"sum\")",
        "transform returns the group result",
    );

    // (6) Manual-only variants withhold fixes for side effects and nested conditionals.
    assert_manual(
        "apply-date-expression",
        "s.map(lambda t: t.year + next(it))",
    );
    assert_manual(
        "apply-recomputes-aggregate",
        "s.map(lambda x: x - (df[\"b\"].mean() if flag else 0))",
    );

    // (7) column-loop withholds fix on single-use iterators.
    assert_manual(
        "column-loop",
        "cols = iter([\"a\", \"b\"])\nfor c in cols:\n    df[c] = df[c].shift(1)",
    );

    // (8) chained-assignment skips known NumPy structured arrays.
    assert_clean(
        "chained-assignment",
        "arr = np.zeros(3, dtype=[(\"value\", float)])\narr[\"value\"][0] = 1",
    );
}

#[test]
fn audit3_pandas_regressions() {
    // Side-effecting copy= must withhold fix; foreign module receiver xr.align must not fire.
    assert_manual(
        "deprecated-in-pandas-3",
        "pd.concat(parts, copy=record_choice())",
    );
    assert_clean(
        "deprecated-in-pandas-3",
        "import xarray as xr\nxr.align(a, b, copy=False)",
    );

    // Parenthesized callable and unparenthesized generator in date-range-then-localize withhold fix.
    assert_manual(
        "date-range-then-localize",
        "(pd.date_range(a, b).tz_localize)(zone)",
    );
    assert_manual(
        "date-range-then-localize",
        "pd.date_range(a, b).tz_localize(z for z in zones)",
    );

    // filter-before-frame preserves parenthesized conditional operand.
    assert_fix(
        "filter-before-frame",
        "out = pd.DataFrame([r for r in rows if r[0] == (a if flag else b)])",
        "out = pd.DataFrame(rows)\nout = out[out[0] == (a if flag else b)]",
        "tests every record in Python",
    );
}

#[test]
fn groupby_apply_reads_key() {
    let rule = "groupby-apply-reads-key";
    for (before, after) in [
        (
            r#"labels = df.groupby("region").apply(lambda group: group["region"].iloc[0] + ": " + ", ".join(group["site"]))"#,
            r#"labels = df.groupby("region").apply(lambda group: group.name + ": " + ", ".join(group["site"]))"#,
        ),
        (
            r#"df.groupby(by="k", sort=False).apply(lambda g: (g['k'].iat[0], g["k"].values[0], len(g)))"#,
            r#"df.groupby(by="k", sort=False).apply(lambda g: (g.name, g.name, len(g)))"#,
        ),
    ] {
        assert_fix(rule, before, after, "Read the group key from ");
    }
    for line in [
        // The name of a group with two keys is a tuple, and a whole column needs another rewrite.
        r#"df.groupby(["k", "s"]).apply(lambda g: g["s"].iloc[0])"#,
        r#"df.groupby(df["k"]).apply(lambda g: g["k"].iloc[0])"#,
        r#"df.groupby("k").apply(lambda g: g["k"])"#,
        r#"df.groupby("k").apply(lambda g: g["k"].iloc[0] + str(g["k"].nunique()))"#,
        r#"df.groupby("k").apply(lambda g: g["k"].iloc[-1])"#,
        r#"df.groupby("k").apply(lambda g: [g["k"].iloc[0] for g in parts(g)])"#,
        r#"df.groupby("k").apply(lambda g: map(lambda g: g["k"].iloc[0], g))"#,
        "df.groupby(\"k\").apply(lambda g: g[\"k\"].iloc[  # first\n    0])",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.groupby("k").apply(lambda g: g.name + str(len(g)))"#,
        r#"df.groupby("k").apply(lambda g: g["a"].sum())"#,
        r#"df.groupby("k").apply(lambda g: df["k"].iloc[0])"#,
        r#"df.groupby("k")[["k", "a"]].apply(lambda g: g["k"].iloc[0])"#,
        r#"df.groupby("k").agg(lambda g: g["k"].iloc[0])"#,
        "df.groupby(key).apply(lambda g: g[key].iloc[0])",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_filter_lambda() {
    let rule = "groupby-filter-lambda";
    for (before, after) in [
        (
            r#"selected = df.groupby("region").filter(lambda group: len(group) > 10)"#,
            r#"selected = df[df.groupby("region")["region"].transform("size") > 10]"#,
        ),
        (
            r#"df[df["a"] > 0].groupby("k").filter(lambda g: len(g) == 1).head()"#,
            r#"df[df["a"] > 0][df[df["a"] > 0].groupby("k")["k"].transform("size") == 1].head()"#,
        ),
        (
            r#"(a + b).groupby("k").filter(lambda g: (len(g)) > 1)"#,
            r#"(a + b)[(a + b).groupby("k")["k"].transform("size") > 1]"#,
        ),
    ] {
        assert_fix(rule, before, after, "transform(\"size\")");
    }
    for line in [
        r#"load().groupby("k").filter(lambda g: len(g) > 1)"#,
        r#"df.groupby("k").filter(lambda g: len(g) > 1 < limit)"#,
        "df.groupby(\"k\").filter(  # large groups\n    lambda g: len(g) > 1)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.groupby("k").filter(lambda g: g["b"].mean() > 0)"#,
        r#"df.groupby("k").filter(lambda g: len(g) > limit)"#,
        r#"df.groupby("k").filter(lambda g: 10 < len(g))"#,
        r#"df.groupby("k").filter(lambda g: len(df) > 10)"#,
        r#"df.groupby(["k", "s"]).filter(lambda g: len(g) > 10)"#,
        r#"df.groupby("k", sort=False).filter(lambda g: len(g) > 10)"#,
        r#"df.groupby("k").filter(lambda g: len(g) > 10, dropna=False)"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_first_skips_missing() {
    let rule = "groupby-first-skips-missing";
    for (before, after) in [
        (
            r#"first = df.groupby("region").first()"#,
            r#"first = df.groupby("region").first(skipna=False)"#,
        ),
        (
            r#"df.groupby("k")[["a", "b"]].last().head()"#,
            r#"df.groupby("k")[["a", "b"]].last(skipna=False).head()"#,
        ),
        (
            r#"df.groupby("k")[columns].last()"#,
            r#"df.groupby("k")[columns].last(skipna=False)"#,
        ),
        (
            r#"df.groupby("k").resample("D").first()"#,
            r#"df.groupby("k").resample("D").first(skipna=False)"#,
        ),
    ] {
        assert_fix(rule, before, after, "one result row can mix rows");
    }
    assert_manual(rule, "df.groupby(\"k\").first(\n    # one row\n)");
    for line in [
        r#"df.groupby("k")["b"].last()"#,
        r#"df.groupby("k")[["b"]].last()"#,
        r#"df.groupby("k").b.last()"#,
        r#"df.groupby("k")["b"].resample("D").last()"#,
        r#"df.groupby("k").first(skipna=False)"#,
        "pd.Series(values).groupby(keys).first()",
        r#"df.groupby("k").rolling(3).first()"#,
        r#"df.resample("D").first()"#,
        "queue.first()",
    ] {
        assert_clean(rule, line);
    }
    assert_fix(
        rule,
        r#"df.groupby("k")[[*columns]].first()"#,
        r#"df.groupby("k")[[*columns]].first(skipna=False)"#,
        "first()",
    );
}

#[test]
fn groupby_lambda_passes_a_name() {
    let rule = "groupby-lambda";
    for (before, after) in [
        (
            r#"maximum = df.groupby("region")["load"].agg(lambda group: group.max())"#,
            r#"maximum = df.groupby("region")["load"].agg("max")"#,
        ),
        (
            r#"g["b"].transform(lambda v: v.sum())"#,
            r#"g["b"].transform("sum")"#,
        ),
        (
            "g.aggregate(func=lambda v: v.nunique())",
            r#"g.aggregate(func="nunique")"#,
        ),
        (
            r#"g.agg({"b": lambda v: v.max(), "a": "sum"})"#,
            r#"g.agg({"b": "max", "a": "sum"})"#,
        ),
        (
            r#"g.agg(low=("b", lambda v: v.min()), high=("b", "max"))"#,
            r#"g.agg(low=("b", "min"), high=("b", "max"))"#,
        ),
        ("g.agg(np.sum)", r#"g.agg("sum")"#),
        (
            r#"df.pivot_table(index="k", values="b", aggfunc=np.mean)"#,
            r#"df.pivot_table(index="k", values="b", aggfunc="mean")"#,
        ),
        (
            r#"df.pivot_table(index="k", aggfunc=lambda v: v.std())"#,
            r#"df.pivot_table(index="k", aggfunc="std")"#,
        ),
        (
            "from pandas import pivot_table\npivot_table(df, index=\"k\", aggfunc=np.prod)",
            "from pandas import pivot_table\npivot_table(df, index=\"k\", aggfunc=\"prod\")",
        ),
    ] {
        assert_fix(rule, before, after, "Pass the name \"");
    }
    let both = check(
        rule,
        &format!("{IMPORTS}g.agg({{\"a\": np.sum, \"b\": lambda v: v.max()}})\n"),
    );
    assert_eq!(both.len(), 2);
    for line in [
        // `agg` hands the further arguments to the function.
        "g.agg(np.sum, axis=0)",
        "g.agg(lambda v: (  # largest\n    v.max()))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"g["b"].agg([lambda v: v.mean(), "sum"])"#,
        r#"g["b"].agg(np.median)"#,
        r#"g["b"].agg(np.std)"#,
        r#"g["b"].agg(lambda v: v.max() - v.min())"#,
        r#"g["b"].agg(lambda v: w.max())"#,
        r#"g["b"].agg(lambda v, w=1: v.max())"#,
        r#"g["b"].agg("max")"#,
        r#"g.agg(low=(lambda v: v.min(), "b"))"#,
        r#"df["b"].rolling(3).agg(lambda v: v.max())"#,
        r#"df["b"].expanding().agg(np.max)"#,
        r#"df["b"].apply(lambda v: v.max())"#,
        r#"df.pivot_table(index="k", aggfunc={"b": np.mean})"#,
        "import other as np\ng.agg(np.sum)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_lambda_on_a_resampler_and_with_arguments() {
    let rule = "groupby-lambda";
    for (before, after, message) in [
        (
            r#"ts[["b"]].resample("D").apply(lambda v: v.sum())"#,
            r#"ts[["b"]].resample("D").apply("sum")"#,
            r#"Write ts[["b"]].resample("D").apply("sum"), which runs without Python per bin."#,
        ),
        (
            r#"ts.resample("D")["b"].agg(lambda v: v.first())"#,
            r#"ts.resample("D")["b"].agg("first")"#,
            "once per bin",
        ),
        (
            r#"ts.resample("D")["b"].agg(np.max)"#,
            r#"ts.resample("D")["b"].agg("max")"#,
            r#"A NumPy function passed to a resampler runs once per bin. Write ts.resample("D")["b"].agg("max")."#,
        ),
        (
            r#"df.groupby("k")["w"].agg(lambda v: v.quantile(0.9))"#,
            r#"df.groupby("k")["w"].quantile(0.9)"#,
            r#"once per group. Write df.groupby("k")["w"].quantile(0.9)."#,
        ),
        (
            r#"df.groupby("k")["w"].aggregate(lambda v: v.std(ddof=0))"#,
            r#"df.groupby("k")["w"].std(ddof=0)"#,
            "Write ",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"ts.resample("D").agg(np.median)"#,
        r#"ts.resample("D")["b"].apply(np.std)"#,
        r#"df.groupby("k")["b"].agg(lambda v: (v > 0).sum())"#,
        r#"df.groupby("k")["b"].agg(lambda v: (v <= limit).mean())"#,
        // `axis=0` of the column would become `ddof=0`.
        r#"df.groupby("k")["b"].agg(lambda v: v.std(0))"#,
        r#"df.groupby("k")["b"].agg(lambda v: v.var(skipna=False))"#,
        r#"df.groupby("k")["b"].agg(lambda v: v.quantile(1 - 1 / len(v), interpolation="lower"))"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"ts.resample("D").agg(lambda v: v.prod())"#,
        r#"ts.resample("D").agg(np.prod)"#,
        r#"ts.resample("D").agg(lambda v: v.index.max())"#,
        r#"ts.resample("D").transform(lambda v: v.sum())"#,
        r#"df.groupby("k")["w"].agg(lambda v: v.quantile(q))"#,
        r#"df.groupby("k")["w"].transform(lambda v: v.quantile(0.9))"#,
        r#"df.groupby("k")["b"].agg(lambda v: (0 < v).sum())"#,
        r#"df.groupby("k")["b"].agg(lambda v: (v > 0).any())"#,
        r#"df.groupby("k").agg(share=("load", lambda v: (v <= 1).mean()))"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_lambda_arithmetic() {
    let rule = "groupby-lambda-arithmetic";
    for (before, after, message) in [
        (
            r#"share = df.groupby("region")["load"].transform(lambda group: group / group.sum())"#,
            r#"share = df["load"] / df.groupby("region")["load"].transform("sum")"#,
            "Divide the column by transform(\"sum\") instead.",
        ),
        (
            r#"df.groupby("k")["b"].transform(lambda v: (v - v.mean()) / v.std())"#,
            r#"(df["b"] - df.groupby("k")["b"].transform("mean")) / df.groupby("k")["b"].transform("std")"#,
            "Compute the z-score",
        ),
        (
            r#"df.groupby(["k", "s"], sort=False)["b"].transform(lambda v: v.fillna(v.mean())).sum()"#,
            r#"df["b"].fillna(df.groupby(["k", "s"], sort=False)["b"].transform("mean")).sum()"#,
            "Fill the gaps from transform(\"mean\")",
        ),
        (
            r#"df.groupby("k")["b"].transform(lambda v: v - v.median())"#,
            r#"df["b"] - df.groupby("k")["b"].transform("median")"#,
            "Subtract the group value",
        ),
        (
            r#"df.groupby("k")["w"].transform(lambda v: v / v.max()).round(2)"#,
            r#"(df["w"] / df.groupby("k")["w"].transform("max")).round(2)"#,
            "Divide the whole column by the group value.",
        ),
        (
            r#"1 - df.groupby(keys())[["w", "b"]].transform(lambda v: v / v.count())"#,
            r#"1 - (df[["w", "b"]] / df.groupby(keys())[["w", "b"]].transform("count"))"#,
            "Divide the whole column",
        ),
        (
            r#"df.groupby("k")["w"].transform(lambda v: (v - v.min()) / (v.max() - v.min()))"#,
            r#"(df["w"] - df.groupby("k")["w"].transform("min")) / (df.groupby("k")["w"].transform("max") - df.groupby("k")["w"].transform("min"))"#,
            r#"as in (df["w"] - df.groupby("k")["w"].transform("min")) / ("#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "g.transform(lambda v: (v - v.min()) / (v.max() - v.min()))",
        r#"load().groupby("k")["w"].transform(lambda v: v / v.sum())"#,
        r#"df.groupby(keys())["w"].transform(lambda v: (v - v.mean()) / v.std())"#,
        "df.groupby(\"k\")[\"w\"].transform(  # share\n    lambda v: v / v.sum())",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "g.transform(lambda v: v / v.sum())",
        r#"df.groupby("k").transform(lambda v: v - v.mean())"#,
        r#"df.groupby("k")["w"].transform(lambda v: v / v.max() + 1)"#,
        r#"df.groupby("k")["w"].transform(lambda v: v - v.sum())"#,
        r#"df.groupby("k")["w"].transform(lambda v: v - v.std())"#,
        r#"df.groupby("k")["w"].transform(lambda v: v * v.sum())"#,
        r#"df.groupby("k")["w"].transform(lambda v: v.sum() / v)"#,
        r#"df.groupby("k")["w"].transform(lambda v: v.fillna(v.median()))"#,
        r#"df.groupby("k")["w"].transform(lambda v: (v - v.mean()) / v.std(ddof=0))"#,
        r#"df.groupby("k")["w"].transform(lambda v: (v - v.min()) / (v.max() + v.min()))"#,
        r#"df.groupby("k")["w"].agg(lambda v: v / v.sum())"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_lambda_window() {
    let rule = "groupby-lambda-window";
    for (before, after) in [
        (
            r#"previous = df.groupby("region")["load"].transform(lambda group: group.shift(1))"#,
            r#"previous = df.groupby("region")["load"].shift(1)"#,
        ),
        ("g.transform(lambda v: v.cumsum())", "g.cumsum()"),
        (
            r#"g.transform(lambda v: v.rank(method="first", pct=True)) > 1"#,
            r#"g.rank(method="first", pct=True) > 1"#,
        ),
        (
            "g.transform(lambda v: v.shift(periods=n, fill_value=0))",
            "g.shift(periods=n, fill_value=0)",
        ),
        (
            "g.transform(lambda v: v.ffill(limit=2))",
            "g.ffill(limit=2)",
        ),
    ] {
        assert_fix(rule, before, after, "A lambda in transform runs in Python");
    }
    for line in [
        // The groupby methods have no `axis`.
        "g.transform(lambda v: v.rank(0))",
        "g.transform(lambda v: v.cumsum(axis=0))",
        "g.transform(lambda v: v.shift(  # previous\n    1))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "g.transform(lambda v: v.shift(len(v) // 2))",
        r#"g.transform(lambda v: v.shift(1, freq="D"))"#,
        r#"g.transform(lambda v: v.shift(1, "D"))"#,
        r#"g.transform(lambda v: v.shift("D"))"#,
        "g.transform(lambda v: v.shift(*args))",
        "g.transform(lambda v: v.shift(**options))",
        "g.transform(lambda v: v.cumsum() / v.sum())",
        "g.transform(lambda v: v.rolling(7).mean())",
        r#"ts.resample("D").transform(lambda v: v.cumsum())"#,
        r#"ts.resample("D")["b"].transform(lambda v: v.rank())"#,
        "g.apply(lambda v: v.shift(1))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_loop_collects() {
    let rule = "groupby-loop-collects";
    let message = "This loop appends one summary per group. Use named aggregation, as in ";
    assert_fix(
        rule,
        r#"rows = []
for region, part in df.groupby("region"):
    rows.append((region, len(part), float(part["price"].median())))
summary = pd.DataFrame(rows, columns=["region", "offers", "median_price"])"#,
        r#"summary = df.groupby("region", as_index=False).agg(
    offers=("price", "size"),
    median_price=("price", "median"),
)"#,
        message,
    );
    assert_fix(
        rule,
        r#"def f(df):
    rows: list[tuple] = []
    for k, part in df[df["a"] > 0].groupby("k", sort=False):
        rows.append((k, part["a"].sum(), part["b"].nunique()))
    return pd.DataFrame(rows, columns=["k", "total", "kinds"])"#,
        r#"def f(df):
    return df[df["a"] > 0].groupby("k", sort=False, as_index=False).agg(
        total=("a", "sum"),
        kinds=("b", "nunique"),
    )"#,
        message,
    );
    let frame = r#"out = pd.DataFrame(rows, columns=["k", "n"])"#;
    for (row, rest) in [
        // Another first value, a value that `agg` cannot name, or no column for the size.
        (r#"(1, part["a"].sum())"#, frame),
        (r#"(k, part["a"].sum() + 1)"#, frame),
        (r#"(k, part["a"].quantile(0.9))"#, frame),
        (r#"(k, part[["a"]].sum())"#, frame),
        (
            r#"{"k": k, "n": part["a"].sum()}"#,
            "out = pd.DataFrame(rows)",
        ),
        // Another frame, or a later read of the list or of the loop variables.
        (r#"(k, part["a"].sum())"#, "out = pd.DataFrame(rows)"),
        (
            r#"(k, part["a"].sum())"#,
            r#"out = pd.DataFrame(rows, columns=["key", "n"])"#,
        ),
        (
            r#"(k, part["a"].sum())"#,
            r#"out = pd.DataFrame(rows, columns=["k", "n b"])"#,
        ),
        (
            r#"(k, part["a"].sum())"#,
            r#"out = pd.DataFrame(rows, columns=["k", "func"])"#,
        ),
        (
            r#"(k, part["a"].sum())"#,
            "out = pd.DataFrame(rows, columns=[\"k\", \"n\"])\nprint(rows)",
        ),
        (
            r#"(k, part["a"].sum())"#,
            "out = pd.DataFrame(rows, columns=[\"k\", \"n\"])\nprint(k)",
        ),
        (r#"(k, part["a"].sum())"#, "print(rows)"),
    ] {
        assert_manual(
            rule,
            &format!(
                "rows = []\nfor k, part in df.groupby(\"k\"):\n    rows.append({row})\n{rest}"
            ),
        );
    }
    for head in [
        r#"for k, part in df.groupby(["k"]):"#,
        r#"for k, part in df.groupby("k", as_index=True):"#,
        r#"for k, part in df.groupby("k")[["a"]]:"#,
        "for k, part in df.groupby(\"k\"):  # per key",
        "for k, part in df.groupby(\"k\"):\n    print(k)",
    ] {
        assert_manual(
            rule,
            &format!("rows = []\n{head}\n    rows.append((k, part[\"a\"].sum()))\n{frame}"),
        );
    }
    for line in [
        "for _, part in df.groupby(\"k\"):\n    models.append(fit(part))",
        "for k, part in df.groupby(\"k\"):\n    rows.append((k, len(part)))",
        "for k, part in df.groupby(\"k\"):\n    rows[k] = part[\"a\"].sum()",
        "for part in parts:\n    rows.append(part[\"a\"].sum())",
        "import itertools\nfor k, part in itertools.groupby(rows):\n    out.append(np.array(part).sum())",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn groupby_then_reset_index() {
    let rule = "groupby-then-reset-index";
    for (before, after) in [
        (
            r#"totals = df.groupby("region")["load"].sum().reset_index()"#,
            r#"totals = df.groupby("region", as_index=False)["load"].sum()"#,
        ),
        (
            r#"df.groupby(["k", "s"], sort=False).mean(numeric_only=True).reset_index().head()"#,
            r#"df.groupby(["k", "s"], sort=False, as_index=False).mean(numeric_only=True).head()"#,
        ),
        (
            "x = (\n    df.groupby(\n        \"k\",\n    )\n    .max()\n    .reset_index()\n)",
            "x = (\n    df.groupby(\n        \"k\", as_index=False,\n    )\n    .max()\n)",
        ),
    ] {
        assert_fix(rule, before, after, "Pass as_index=False to groupby");
    }
    for line in [
        r#"df.groupby(**options)["a"].sum().reset_index()"#,
        r#"(df.groupby("k")["a"].sum().reset_index)()"#,
        "x = (\n    df.groupby(\"k\")\n    .max()  # peak\n    .reset_index()\n)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.groupby("k").size().reset_index()"#,
        r#"df.groupby("k")["a"].sum().reset_index(name="total")"#,
        r#"df.groupby("k", as_index=True)["a"].sum().reset_index()"#,
        r#"df.groupby("k")["a"].rolling(3).sum().reset_index()"#,
        "df.sum().reset_index()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn in_column() {
    let rule = "in-column";
    for (before, after, message) in [
        (
            r#"found = 2 in df["load"]"#,
            r#"found = (df["load"] == 2).any()"#,
            r#"Write (df["load"] == 2).any(), or df["load"].isin(values) for many values."#,
        ),
        (
            r#"x = a and (b or c) not in self.raw_df["load"]"#,
            r#"x = a and not (self.raw_df["load"] == (b or c)).any()"#,
            "The not in operator on a column checks its index labels",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "found = (2 in  # id\n    df[\"load\"])");
    for line in [
        r#"2 in data["load"]"#,
        "2 in df[column]",
        r#"2 in df[["load"]]"#,
        r#"2 in df["load"].to_numpy()"#,
        r#""load" in df.columns"#,
        r#"2 in df["load"] in tables"#,
        r#"2 == df["load"]"#,
        "frame = {}\n2 in frame[\"load\"]",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn index_loop() {
    let rule = "index-loop";
    let message = "A loop over index labels runs Python once per row.";
    for (before, after) in [
        (
            "out = []\nfor label in df.index:\n    out.append(df.loc[label, \"load\"] * df.loc[label, \"weight\"])",
            r#"out = (df["load"] * df["weight"]).tolist()"#,
        ),
        (
            "out: list[float] = []\nfor i in self.df.index:\n    out.append(self.df[\"a\"][i])",
            r#"out: list[float] = self.df["a"].tolist()"#,
        ),
        (
            r#"x = [2 * -df.at[i, "a"] + 1 for i in df.index]"#,
            r#"x = (2 * -df["a"] + 1).tolist()"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"{df.loc[i, "a"] for i in df.index}"#,
        r#"{i: df.at[i, "a"] for i in df.index}"#,
        r#"sum(df.loc[i, "a"] for i in df.index)"#,
        "[df.loc[i] for i in df.index]",
        r#"[df.loc[i, "a"] for i in df.index if i]"#,
        r#"[df.loc[i, "a"] * i for i in df.index]"#,
        r#"[f(df.loc[i, "a"]) for i in df.index]"#,
        "[df.loc[i, c] for i in df.index for c in names]",
        r#"[load().loc[i, "a"] for i in load().index]"#,
        "for i in df.index:\n    out.append(df.loc[i, \"a\"])",
        "for i in df.index:\n    df.loc[i, \"b\"] = df.loc[i, \"a\"] * 2",
        "out = []\nfor i in df.index:\n    out.append(df.loc[i, \"a\"])\nprint(i)",
        "out = [0]\nfor i in df.index:\n    out.append(df.loc[i, \"a\"])",
        "out = []\nfor i in df.index:\n    # value\n    out.append(df.loc[i, \"a\"])",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "[str(i) for i in df.index]",
        r#"[df.loc[i, "a"] for i in other.index]"#,
        r#"[df.loc[j, "a"] for i in df.index]"#,
        "[df.iloc[i, 0] for i in df.index]",
        r#"[df.loc[i, "a"] for i in labels]"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn index_loop_leaves_test_files_alone() {
    let source = format!("{IMPORTS}x = [df.loc[i, \"a\"] for i in df.index]\n");
    let rules = RuleSet::from_selectors(&["pandas/index-loop".to_string()], &[]).unwrap();
    for (path, count) in [
        ("src/report.py", 1),
        ("src/testing.py", 1),
        ("tests/report.py", 0),
        ("src/test_report.py", 0),
        ("src/report_test.py", 0),
        ("src/conftest.py", 0),
    ] {
        let result = xpx::check_source(&source, Path::new(path), &rules);
        assert_eq!(result.diagnostics.len(), count, "{path}");
    }
}

#[test]
fn index_plus_offset() {
    let rule = "index-plus-offset";
    let bound = "ts = load()\n";
    for (before, after) in [
        (
            "ts.index = ts.index + pd.Timedelta(hours=6)",
            "ts = ts.shift(freq=pd.Timedelta(hours=6))",
        ),
        (
            "ts.index += timedelta(days=1)",
            "ts = ts.shift(freq=timedelta(days=1))",
        ),
        (
            "ts.index += pd.offsets.MonthEnd() * 2",
            "ts = ts.shift(freq=pd.offsets.MonthEnd() * 2)",
        ),
        (
            "ts.index = ts.index + (\n    pd.DateOffset(months=1)\n)",
            "ts = ts.shift(freq=(\n    pd.DateOffset(months=1)\n))",
        ),
        (
            "import datetime as dt\nts.index += dt.timedelta(days=1)",
            "import datetime as dt\nts = ts.shift(freq=dt.timedelta(days=1))",
        ),
    ] {
        assert_fix(
            rule,
            &format!("{bound}{before}"),
            &format!("{bound}{after}"),
            "Write ts = ts.shift(freq=",
        );
    }
    assert_fix(
        rule,
        "def f(ts):\n    ts.index += timedelta(days=1)",
        "def f(ts):\n    ts = ts.shift(freq=timedelta(days=1))",
        "shift(freq=)",
    );
    for line in [
        // The assignment would make `ts` a local variable.
        "ts = load()\ndef f():\n    ts.index += timedelta(days=1)",
        "ts = load()\nts.index += timedelta(  # one day\n    days=1)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "other.index = ts.index + timedelta(days=1)",
        "ts.index = ts.index - timedelta(days=1)",
        "ts.index -= timedelta(days=1)",
        "ts.index += 1",
        "ts.index = ts.index + offset",
        "ts.columns += timedelta(days=1)",
        "self.ts.index += timedelta(days=1)",
        "a = ts.index = ts.index + timedelta(days=1)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn index_time_mask() {
    let rule = "index-time-mask";
    let time = "from datetime import time\nimport datetime as dt\n";
    for (before, after) in [
        (
            "noon = ts[ts.index.time == time(12)]",
            "noon = ts.at_time(time(12))",
        ),
        (
            "(a + b).loc[(a + b).index.time == dt.time(12, 30)].sum()",
            "(a + b).at_time(dt.time(12, 30)).sum()",
        ),
    ] {
        assert_fix_safety(
            rule,
            &format!("{time}{before}"),
            &format!("{time}{after}"),
            true,
        );
    }
    for (before, after) in [
        (
            "ts.loc[ts.index.time == datetime(2024, 1, 1, 12).time()]",
            "ts.at_time(datetime(2024, 1, 1, 12).time())",
        ),
        (
            "ts[ts.index.time == start.time()]",
            "ts.at_time(start.time())",
        ),
    ] {
        assert_fix_safety(
            rule,
            &format!("{time}{before}"),
            &format!("{time}{after}"),
            false,
        );
    }
    for (before, after) in [
        (
            "working = ts[(ts.index.hour >= 8) & (ts.index.hour < 16)]",
            r#"working = ts.between_time("8:00", "16:00", inclusive="left")"#,
        ),
        (
            "ts.loc[(ts.index.hour >= 0) & (ts.index.hour < 23)]",
            r#"ts.between_time("0:00", "23:00", inclusive="left")"#,
        ),
    ] {
        assert_fix_safety(rule, before, after, false);
    }
    for line in [
        // A time with a zone never equals `index.time`.
        "from datetime import time\nts[ts.index.time == time(12, tzinfo=zone)]",
        "from datetime import time\nts[ts.index.time == time(12, 0, 0, 0, zone)]",
        "from datetime import time\nload()[load().index.time == time(12)]",
        "from datetime import time\nts[ts.index.time == time(  # noon\n    12)]",
        // The masks select nothing.
        "ts[(ts.index.hour >= 22) & (ts.index.hour < 6)]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"ts[ts.index.time == "12:00"]"#,
        "import time\nts[ts.index.time == time.time()]",
        "from datetime import time\nts[ts.index.time == time(12)] = 0",
        "from datetime import time\nts[ts.index.time >= time(12)]",
        "from datetime import time\nts[other.index.time == time(12)]",
        "ts[(ts.index.hour >= 8) & (ts.index.hour < 24)]",
        "ts[(ts.index.hour >= start) & (ts.index.hour < end)]",
        "ts[(ts.index.hour > 8) & (ts.index.hour < 16)]",
        "ts[(ts.index.hour >= 8) | (ts.index.hour < 16)]",
        "ts[(ts.index.hour >= 8) & (ts.index.hour < 16)] = 0",
        "ts[(ts.index.hour >= 8) & (ts.index.hour < 0)]",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn index_year_mask() {
    let rule = "index-year-mask";
    for (before, after) in [
        (
            "year = df[df.index.year == 2023]",
            r#"year = df.loc["2023"]"#,
        ),
        (
            "self.df.loc[self.df.index.year == 2023].sum()",
            r#"self.df.loc["2023"].sum()"#,
        ),
        ("df[df.index.year == 2023] = 0", r#"df.loc["2023"] = 0"#),
    ] {
        assert_fix(rule, before, after, "selects the year without a mask");
    }
    for line in [
        "df[df.index.year == 23]",
        "load()[load().index.year == 2023]",
        "df[df.index.year  # calendar year\n    == 2023]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "df[df.index.month == 3]",
        "df[df.index.year == year]",
        "df[df.index.year >= 2023]",
        "df[other.index.year == 2023]",
        r#"df.loc[df.index.year == 2023, "a"]"#,
        r#"df[df["d"].dt.year == 2023]"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn inline_column_list() {
    let rule = "inline-column-list";
    let names = r#"output_columns = ["a", "b", "c"]"#;
    for (before, after) in [
        (r#"x = df[["a", "b", "c"]]"#, "x = df[output_columns]"),
        (
            r#"df.loc[df["a"] > 50, ["a", "b", "c"]] = 0"#,
            r#"df.loc[df["a"] > 50, output_columns] = 0"#,
        ),
        (
            r#"df.groupby(["a", "b", "c"])["d"].sum()"#,
            r#"df.groupby(output_columns)["d"].sum()"#,
        ),
        (
            r#"df.merge(other, on=["a", "b", "c"])"#,
            "df.merge(other, on=output_columns)",
        ),
        (
            r#"pd.read_csv(path, usecols=["a", "b", "c"])"#,
            "pd.read_csv(path, usecols=output_columns)",
        ),
        (
            r#"parts = [part[["a", "b", "c"]] for part in parts]"#,
            "parts = [part[output_columns] for part in parts]",
        ),
    ] {
        assert_fix(
            rule,
            before,
            &format!("{names}\n{after}"),
            "Give the list a name first",
        );
    }
    assert_fix(
        rule,
        "def f(df, output_columns):\n    if df.empty:\n        return df[[\n            \"a\",  # key\n            \"b\",\n            \"c\",\n        ]]",
        "def f(df, output_columns):\n    if df.empty:\n        output_columns_2 = [\n            \"a\",  # key\n            \"b\",\n            \"c\",\n        ]\n        return df[output_columns_2]",
        "written inside the expression",
    );
    for line in [
        r#"df[[f"{x}_a", "b", "c"]]"#,
        r#"if ready: x = df[["a", "b", "c"]]"#,
        "class Report:\n    data = df[[\"a\", \"b\", \"c\"]]",
        "class Report:\n    read = lambda self: df[[\"a\", \"b\", \"c\"]]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df[["a", "b"]]"#,
        r#"df[["a", "b", name]]"#,
        r#"df[["a", "b", "c" "d"]]"#,
        r#"["a", "b", "c"][0]"#,
        r#"["a", "b", "c"][["a", "b", "c"]]"#,
        r#"df["k"].isin(["a", "b", "c"])"#,
        r#"g.agg(["sum", "mean", "max"])"#,
        r#"pd.DataFrame(data, columns=["a", "b", "c"])"#,
        r#"DataFrame(data, columns=["a", "b", "c"])"#,
        r#"df.rename(names=["a", "b", "c"])"#,
        r#"subprocess.run(["a", "b", "c"])"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn inline_column_list_gives_each_list_its_own_name() {
    let mut source = format!(
        "{IMPORTS}x = df[[\"a\", \"b\", \"c\"]]\nwhile x[[\"d\", \"e\", \"f\"]].any():\n    x = df[[\"g\", \"h\", \"i\"]]\n"
    );
    for _ in 0..3 {
        let diagnostics = check("inline-column-list", &source);
        let (fixed, count) = apply_fixes(&source, &diagnostics, true);
        assert_eq!(count, 1);
        source = fixed;
    }
    assert_eq!(
        source,
        format!(
            "{IMPORTS}output_columns = [\"a\", \"b\", \"c\"]\nx = df[output_columns]\noutput_columns_2 = [\"d\", \"e\", \"f\"]\nwhile x[output_columns_2].any():\n    output_columns_3 = [\"g\", \"h\", \"i\"]\n    x = df[output_columns_3]\n"
        )
    );
}

#[test]
fn inplace_on_column() {
    let rule = "inplace-on-column";
    for (before, after) in [
        (
            r#"df["load"].fillna(0, inplace=True)"#,
            r#"df["load"] = df["load"].fillna(0)"#,
        ),
        (
            r#"df.loc[:, "a"].clip(0, 10, inplace=True)"#,
            r#"df.loc[:, "a"] = df.loc[:, "a"].clip(0, 10)"#,
        ),
        (
            "df[column].replace(inplace=True, to_replace={1: 2})",
            "df[column] = df[column].replace(to_replace={1: 2})",
        ),
        (
            r#"df[["a", "b"]].ffill(inplace=True)"#,
            r#"df[["a", "b"]] = df[["a", "b"]].ffill()"#,
        ),
        (
            r#"df.loc[df["a"] > 0, "b"].fillna(0, inplace=True)"#,
            r#"df.loc[df["a"] > 0, "b"] = df.loc[df["a"] > 0, "b"].fillna(0)"#,
        ),
        (
            "(\n    df[\"a\"]\n    .fillna(\n        0,\n        inplace=True,\n    )  # nothing sold\n)",
            "df[\"a\"] = (\n    df[\"a\"]\n    .fillna(\n        0,\n    )  # nothing sold\n)",
        ),
    ] {
        assert_fix(rule, before, after, "changes a copy under copy-on-write");
    }
    for line in [
        r#"load()["a"].fillna(0, inplace=True)"#,
        r#"df[next(names), "a"].fillna(0, inplace=True)"#,
        "df[\"a\"].fillna(\n    0,  # nothing sold\n    inplace=True)",
        "(df\n    [\"a\"].fillna(0, inplace=True))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.fillna({"a": 0}, inplace=True)"#,
        r#"df["a"].fillna(0, inplace=False)"#,
        r#"df["a"].fillna(0)"#,
        r#"x = df["a"].fillna(0, inplace=True)"#,
        "frames[0].dropna(inplace=True)",
        "frames = {}\nframes[\"a\"].dropna(inplace=True)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn inplace_result_assigned() {
    let rule = "inplace-result-assigned";
    for (before, after) in [
        ("df = df.dropna(inplace=True)", "df = df.dropna()"),
        (
            r#"df["a"] = df["a"].fillna(0, inplace=True)"#,
            r#"df["a"] = df["a"].fillna(0)"#,
        ),
        (
            r#"df = df.sort_values(inplace=True, by="a")"#,
            r#"df = df.sort_values(by="a")"#,
        ),
    ] {
        assert_fix(rule, before, after, "returns None, so df");
    }
    assert_fix(
        rule,
        "first = second = df.dropna(inplace=True)",
        "first = second = df.dropna()",
        "so second is None",
    );
    assert_manual(
        rule,
        "df = df.drop(\n    columns=[\"a\"],  # unused\n    inplace=True)",
    );
    for line in [
        "df.dropna(inplace=True)",
        "df = df.dropna()",
        "df = df.dropna(inplace=False)",
        "df = df.dropna(inplace=flag)",
        "df = dropna(df, inplace=True)",
        "df = df.pipe(clean, options(inplace=True))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn integer_lag_on_datetime_index() {
    let rule = "integer-lag-on-datetime-index";
    let index = r#"ts = df.set_index("day").sort_index()"#;
    for (call, message) in [
        ("shift()", "Integer .shift()"),
        ("shift(1)", "Integer .shift()"),
        ("shift(-1)", "Integer .shift()"),
        ("shift(periods=2, fill_value=0)", "Integer .shift()"),
        ("rolling(7).mean()", "Integer .rolling()"),
        (
            "rolling(window=7, min_periods=1).mean()",
            "Integer .rolling()",
        ),
        ("diff()", "Integer .diff() or .pct_change()"),
        ("diff(-2)", "Integer .diff() or .pct_change()"),
        ("pct_change(periods=7)", "Integer .diff() or .pct_change()"),
        ("ewm(span=7).mean()", ".ewm() without times="),
    ] {
        let source = format!("{IMPORTS}{index}\nx = ts[\"sold\"].{call}\n");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{call}");
        assert!(diagnostics[0].message.starts_with(message), "{call}");
        assert!(diagnostics[0].fix.is_none(), "{call}");
    }
    for call in [
        r#"shift(1, freq="h")"#,
        r#"shift(1, "h")"#,
        "shift(count)",
        "shift(1, **options)",
        r#"rolling("7D").mean()"#,
        r#"rolling(3, on="day").mean()"#,
        "rolling(width).mean()",
        r#"pct_change(freq="D")"#,
        r#"ewm(halflife="2D", times=ts.index).mean()"#,
    ] {
        assert_clean(rule, &format!("{index}\nx = ts[\"sold\"].{call}"));
    }
}

#[test]
fn integer_lag_on_datetime_index_reads_the_code_around_the_call() {
    let rule = "integer-lag-on-datetime-index";
    for source in [
        "def f(ts, index: pd.DatetimeIndex):\n    return ts.shift(1)",
        "def f(ts):\n    ts.index = ts.index.tz_localize(\"UTC\")\n    return ts.shift(1)",
        "def f(path):\n    ts = pd.read_csv(path, parse_dates=[\"when\"], index_col=0)\n    return ts.shift(1)",
        "def f(df):\n    df[\"when\"] = pd.to_datetime(df[\"when\"])\n    return df.set_index(\"when\").shift(1)",
        "def f(df):\n    df[\"day\"] = pd.to_datetime(df[\"day\"])\n    return df.sort_values([\"shop\", \"day\"]).shift(1)",
        "def f(df):\n    ts = df.set_index(\"period\")\n    def lag():\n        return ts.shift(1)\n    return lag()",
        // Another function that fills the gaps does not change this one.
        "def f(df):\n    return df.set_index(\"day\").shift(1)\ndef g(ts):\n    return ts.asfreq(\"D\")",
    ] {
        assert_manual(rule, source);
    }
    for source in [
        "ts.shift(1)",
        r#"df.set_index("shop").shift(1)"#,
        r#"df.sort_values("day").shift(1)"#,
        r#"pd.read_csv(path, parse_dates=["when"]).shift(1)"#,
        "def f(df):\n    return df.set_index(\"day\").asfreq(\"D\").shift(1)",
        "def f(df, days):\n    return df.set_index(\"day\").reindex(days).shift(1)",
        "def f(df):\n    return df.set_index(\"day\")\ndef g(ts):\n    return ts.shift(1)",
        "def f(df):\n    return df.set_index(\"day\").resample(\"D\").sum()\nx = ts.shift(1)",
    ] {
        assert_clean(rule, source);
    }
}

#[test]
fn lambda_in_assign() {
    let rule = "lambda-in-assign";
    for (before, after) in [
        (
            r#"df = df.assign(total=lambda d: d["price"] * d["units"])"#,
            r#"df = df.assign(total=pd.col("price") * pd.col("units"))"#,
        ),
        (
            r#"df.loc[lambda d: d["a"] > 2]"#,
            r#"df.loc[pd.col("a") > 2]"#,
        ),
        (
            r#"df.loc[lambda d: ~(d["a"] > 2), "b"]"#,
            r#"df.loc[~(pd.col("a") > 2), "b"]"#,
        ),
        (
            "df[lambda d: (d['a'] > 2) & (d['b'] < x)]",
            "df[(pd.col('a') > 2) & (pd.col('b') < x)]",
        ),
        (
            "df.assign(b=lambda d: (\n    d[\"a\"]\n    .str.strip()\n))",
            "df.assign(b=(\n    pd.col(\"a\")\n    .str.strip()\n))",
        ),
        (
            r#"df.assign(b=lambda d: d["a"].where(d["c"] > 2, d["a"].max()))"#,
            r#"df.assign(b=pd.col("a").where(pd.col("c") > 2, pd.col("a").max()))"#,
        ),
        (
            r#"df.assign(b=lambda d: d["a"][d["c"] > 2])"#,
            r#"df.assign(b=pd.col("a")[pd.col("c") > 2])"#,
        ),
        (
            r#"df.assign(b=lambda d: d[f"{name}_x"])"#,
            r#"df.assign(b=pd.col(f"{name}_x"))"#,
        ),
    ] {
        assert_fix(rule, before, after, "names a column without a lambda");
    }
    assert_manual(
        rule,
        "df.assign(b=lambda d: (\n    # doubled\n    d[\"a\"] * 2))",
    );
    for line in [
        "df.assign(b=lambda d: 1)",
        "df.assign(b=lambda d: len(d))",
        "df.assign(b=lambda d: d.a * 2)",
        "df.assign(b=lambda d: d[names].sum(axis=1))",
        r#"df.assign(b=lambda d: d["a", "b"])"#,
        r#"df.assign(b=lambda d: d["a"] + len(d))"#,
        r#"df.assign(b=lambda d: np.log(d["a"]))"#,
        r#"df.assign(b=lambda d: d["a"].where(np.isnan(d["b"])))"#,
        r#"df.assign(b=lambda d: d["a"] - other["a"])"#,
        r#"df.assign(b=lambda d: d["a"].map(lambda v: v + 1))"#,
        r#"df.assign(b=lambda d: d["a"].isin([x for x in y]))"#,
        r#"df.assign(b=lambda d, e=1: d["a"])"#,
        r#"df.pipe(lambda d: d["a"] * 2)"#,
        r#"df.assign(**{"b": lambda d: d["a"] * 2})"#,
        r#"df.transform(b=lambda d: d["a"] * 2)"#,
    ] {
        assert_clean(rule, line);
    }
    // `pd.col` raises where Python needs a truth value, and stays as it is inside a list or a text.
    for body in [
        r#"d["a"] if d["b"].any() else 0"#,
        r#"d["a"].any() and d["b"]"#,
        r#"not d["a"].any()"#,
        r#"1 < d["a"] < 3"#,
        r#"1 in d["a"]"#,
        r#"[d["a"].sum()] * 3"#,
        r#"f'{d["a"].sum()}'"#,
        r#"d["a"].isin([d["a"].max()])"#,
        r#"d["a"] << 1"#,
    ] {
        assert_clean(rule, &format!("df.assign(b=lambda d: {body})"));
    }
}

#[test]
fn len_of_filter() {
    let rule = "len-of-filter";
    for (before, after) in [
        (
            r#"count = len(df[df["load"] > 50])"#,
            r#"count = int((df["load"] > 50).sum())"#,
        ),
        (
            r#"len(df[(df["a"] > 50) & (df["b"] < 0)])"#,
            r#"int(((df["a"] > 50) & (df["b"] < 0)).sum())"#,
        ),
        ("len(self.df[~mask])", "int((~mask).sum())"),
        ("len(df.loc[left | right])", "int((left | right).sum())"),
    ] {
        assert_fix(rule, before, after, "Sum the mask");
    }
    assert_manual(rule, "len(df[  # busy\n    df[\"a\"] > 50])");
    assert_manual(rule, "int = float\nlen(df[df[\"a\"] > 50])");
    for line in [
        "len(df)",
        r#"len(df[["a", "b"]])"#,
        r#"len(df["a"])"#,
        "len(df[mask])",
        "len(df[left ^ right])",
        r#"len(load()[df["a"] > 50])"#,
        r#"len(df.loc[df["a"] > 50, "b"])"#,
        "def len(x):\n    return 0\nlen(df[~mask])",
    ] {
        assert_clean(rule, line);
    }
    assert_skips_tests(rule, r#"len(df[df["a"] > 50])"#);
}

/// Assert that `line` is reported in a module but not in a test file.
fn assert_skips_tests(rule: &str, line: &str) {
    let rules = RuleSet::from_selectors(&[format!("pandas/{rule}")], &[]).unwrap();
    let source = format!("{IMPORTS}{line}\n");
    for (path, count) in [
        ("example.py", 1),
        ("latest.py", 1),
        ("tests/example.py", 0),
        ("test_example.py", 0),
        ("example_test.py", 0),
        ("conftest.py", 0),
    ] {
        let result = xpx::check_source(&source, Path::new(path), &rules);
        assert_eq!(result.diagnostics.len(), count, "{rule}: {path}");
    }
}

#[test]
fn level_values_unique() {
    let rule = "level-values-unique";
    for (before, after, message) in [
        (
            r#"regions = df.index.get_level_values("region").unique()"#,
            r#"regions = df.index.unique("region")"#,
            r#"before unique runs. Write df.index.unique("region")."#,
        ),
        (
            "df.index.get_level_values(1).nunique()",
            "df.index.unique(1).nunique()",
            "before nunique runs. Write df.index.unique(1).nunique().",
        ),
        (
            r#"df.index.get_level_values(level="k").unique()"#,
            r#"df.index.unique(level="k")"#,
            r#"Write df.index.unique(level="k")."#,
        ),
        (
            "x = (\n    df.index  # both levels\n    .get_level_values(0)\n    .unique()\n)",
            "x = (\n    df.index  # both levels\n    .unique(0)\n)",
            "before unique runs",
        ),
        (
            "(df.index.get_level_values(0)).unique()",
            "(df.index.unique(0))",
            "before unique runs",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(
        rule,
        "(\n    index.get_level_values(0)  # shop\n    .unique()\n)",
    );
    for line in [
        "df.index.get_level_values(0)",
        "df.index.get_level_values(0).nunique(dropna=False)",
        "df.index.get_level_values(*levels).unique()",
        "df.index.unique(0)",
        r#"df["a"].unique()"#,
    ] {
        assert_clean(rule, line);
    }
    assert_skips_tests(rule, "df.index.get_level_values(0).unique()");
}

#[test]
fn list_over_column() {
    let rule = "list-over-column";
    for (before, after) in [
        (
            r#"names = [name.upper() for name in df["name"]]"#,
            r#"names = df["name"].str.upper().tolist()"#,
        ),
        (
            r#"[v.isdigit() for v in self.raw_df["s"]]"#,
            r#"self.raw_df["s"].str.isdigit().tolist()"#,
        ),
    ] {
        assert_fix(rule, before, after, "A list comprehension over a column");
    }
    for line in [
        r#"[v * 2 for v in df["a"]]"#,
        r#"[v.upper() for v in df["s"] if v]"#,
        r#"[v.split() for v in df["s"]]"#,
        r#"[v.strip("_") for v in df["s"]]"#,
        r#"[w.upper() for v in df["s"]]"#,
        r#"[v.upper() for v in df["s"] for _ in range(2)]"#,
        r#"[(k, v) for k in keys for v in frame2["s"]]"#,
        "[v.upper()  # loud\n for v in df[\"s\"]]",
    ] {
        assert_manual(rule, line);
    }
    for source in [
        "for v in df[\"a\"]:\n    out.append(v * 2)",
        "for k, v in df[\"a\"].items():\n    if v:\n        out.append(k)",
        "for i, v in enumerate(df[\"a\"]):\n    out.append(i * v)",
    ] {
        let diagnostics = check(rule, &format!("{IMPORTS}{source}\n"));
        assert_eq!(diagnostics.len(), 1, "{source}");
        assert!(
            diagnostics[0].message.contains("appends one value per row"),
            "{source}"
        );
        assert!(diagnostics[0].fix.is_none(), "{source}");
    }
    for line in [
        "[c.upper() for c in df.columns]",
        r#"[v.upper() for v in config["names"]]"#,
        r#"[v.upper() for v in df["s"].head()]"#,
        "[v.upper() for v in df[column]]",
        r#"{v.upper() for v in df["s"]}"#,
        "df = {\"s\": [\"a\"]}\n[v.upper() for v in df[\"s\"]]",
        "for v in df[\"a\"]:\n    total += v",
        "for v in config[\"a\"]:\n    out.append(v)",
        "for i, v in enumerate(df[\"a\"], 1):\n    out.append(v)",
        "for v in df[\"a\"]:\n    total += v\nelse:\n    out.append(total)",
    ] {
        assert_clean(rule, line);
    }
    assert_skips_tests(rule, r#"[v.upper() for v in df["s"]]"#);
    assert_skips_tests(rule, "for v in df[\"a\"]:\n    out.append(v)");
}

#[test]
fn literal_contains() {
    let rule = "literal-contains";
    for (before, after) in [
        (
            r#"matches = df["name"].str.contains("load_")"#,
            r#"matches = df["name"].str.contains("load_", regex=False)"#,
        ),
        (
            "names.str.contains('a b', case=False, na=False)",
            "names.str.contains('a b', case=False, na=False, regex=False)",
        ),
        (
            "names.str.contains(\n    (\"ta_\"),  # prefix\n)",
            "names.str.contains(\n    (\"ta_\"), regex=False,  # prefix\n)",
        ),
    ] {
        assert_fix(rule, before, after, "This pattern is plain text");
    }
    for line in [
        r#"names.str.contains("^Al")"#,
        r#"names.str.contains("a.p", case=False)"#,
        r#"names.str.contains("ta_", regex=False)"#,
        r#"names.str.contains("ta_", regex=True)"#,
        r#"names.str.contains("ta_", flags=2)"#,
        r#"names.str.contains("ta_", False)"#,
        r#"names.str.contains("ta_", **options)"#,
        r#"names.str.contains(pat="ta_")"#,
        r#"names.str.contains("a\tb")"#,
        r#"names.str.contains(r"ta_")"#,
        "names.str.contains(pattern)",
        r#"names.contains("ta_")"#,
        r#"names.str.startswith("ta_")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn lookup_per_row() {
    let rule = "lookup-per-row";
    for (before, after, message) in [
        (
            r#"df["price"] = df["item"].apply(lambda item: prices.loc[item, "price"])"#,
            r#"df["price"] = df["item"].map(prices["price"])"#,
            r#"looks one key up in prices per row, in Python. Look the whole column up at once with df["item"].map(prices["price"])."#,
        ),
        (
            r#"df["k"].map(lambda key: self.table.at[key, column])"#,
            r#"df["k"].map(self.table[column])"#,
            "looks one key up in self.table per row",
        ),
        (
            r#"df["k"].apply(lambda key: codes.get(key))"#,
            r#"df["k"].map(codes)"#,
            "This reads codes once per value",
        ),
        (
            r#"df["k"].map(lambda key: codes.get(key, None))"#,
            r#"df["k"].map(codes)"#,
            r#"Pass the dict to map, as in df["k"].map(codes)."#,
        ),
        (
            r#"df["k"].map(lambda key: codes.get(key, np.nan))"#,
            r#"df["k"].map(codes)"#,
            "This reads codes once per value",
        ),
        (
            r#"df["k"].map(lambda key: codes.get(key, float("nan")))"#,
            r#"df["k"].map(codes)"#,
            "This reads codes once per value",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df["k"].apply(lambda key: flat[flat["k"] == key]["v"].iloc[0])"#,
        r#"df["k"].map(lambda key: flat.loc[key == flat["k"], "v"].values[0])"#,
        r#"df["k"].map(lambda key: flat.loc[(flat["k"] == key) & flat["on"], "v"].sum())"#,
        "df[\"k\"].map(  # price\n    lambda key: table.loc[key, \"v\"])",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df["k"].map(table["v"])"#,
        r#"df["k"].map(lambda key: codes.get(key, 0))"#,
        r#"df["k"].map(lambda key: codes.get(key, pd.NA))"#,
        r#"df["k"].map(lambda key: codes.get("a"))"#,
        r#"df["k"].map(lambda key: key.get(key))"#,
        r#"df["k"].map(lambda key: table.loc[key])"#,
        r#"df["k"].map(lambda key: table.loc[key, key])"#,
        r#"df["k"].map(lambda key: table.loc[key, ["a", "b"]])"#,
        r#"df["k"].map(lambda key: table.loc[key, :])"#,
        r#"df["k"].map(lambda key: table.iloc[key, 0])"#,
        r#"df["k"].map(lambda key: flat["k"] == key)"#,
        r#"df["k"].map(lambda key: flat[flat["k"] == 1]["v"].iloc[0])"#,
        r#"df.groupby("k").apply(lambda g: table.loc[g, "v"])"#,
        "import requests\ndf[\"url\"].map(lambda url: requests.get(url))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn mask_precedence() {
    let rule = "mask-precedence";
    for (before, after) in [
        (
            r#"selected = df[df["load"] > 1 & df["wind"] < 3]"#,
            r#"selected = df[(df["load"] > 1) & (df["wind"] < 3)]"#,
        ),
        (
            r#"df["a"] == 1 | df["b"] == 2"#,
            r#"(df["a"] == 1) | (df["b"] == 2)"#,
        ),
        (
            "x = a > 1 & b < 3 | c > 2",
            "x = (a > 1) & (b < 3) | (c > 2)",
        ),
        (
            "x = a > 1 & is_open & b < 3",
            "x = (a > 1) & (is_open) & (b < 3)",
        ),
        (
            "x = is_open & a > 1 & b < 3",
            "x = (is_open) & (a > 1) & (b < 3)",
        ),
        (
            "x = a > 1 | is_open & b < 3",
            "x = (a > 1) | (is_open) & (b < 3)",
        ),
        ("x = a > (1) & (b) < 3", "x = (a > (1)) & ((b) < 3)"),
        (
            "x = df[\n    a > 1\n    & b < 3\n]",
            "x = df[\n    (a > 1) & (b < 3)\n]",
        ),
    ] {
        assert_fix(rule, before, after, "bind tighter than comparisons");
        assert_clean(rule, after);
    }
    assert_manual(rule, "x = df[\n    a > 1  # open\n    & b < 3\n]");
    for line in [
        "(a > 1) & (b < 3)",
        "flags & 4 == 0",
        "flags == (wanted & 4)",
        "a > 1 ^ b",
        "a in b & c",
        "a not in b | c",
        "a is b | c",
        "a < b < c",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn matplotlib_on_frame() {
    let rule = "matplotlib-on-frame";
    let plt =
        "import matplotlib.pyplot as plt\nimport plotly.express as px\nimport seaborn as sns\n";
    for (before, after, message) in [
        (
            r#"plt.scatter(df["score"], df["cost"])"#,
            r#"px.scatter(df, x="score", y="cost")"#,
            r#"Write px.scatter(df, x="score", y="cost") (or set"#,
        ),
        (
            r#"plt.plot(df["score"], df["cost"], color="black")"#,
            r#"px.line(df, x="score", y="cost")"#,
            r#"call df.plot.line(x="score", y="cost"))"#,
        ),
        (
            r#"plt.bar(df["team"], df["score"])"#,
            r#"px.bar(df, x="team", y="score")"#,
            "This draws two columns of df",
        ),
        (
            r#"plt.hist(df["score"])"#,
            r#"px.histogram(df, x="score")"#,
            r#"Write px.histogram(df, x="score")"#,
        ),
        (
            r#"plt.hist(df["score"], bins=4, color="red")"#,
            r#"px.histogram(df, x="score", nbins=4)"#,
            "takes nbins= where matplotlib takes bins=.",
        ),
        (
            r#"sns.scatterplot(data=df, x="score", y="cost", hue="team", s=4)"#,
            r#"px.scatter(df, x="score", y="cost", color="team")"#,
            "seaborn draws df with matplotlib. Write px.scatter(df, ...)",
        ),
        (
            r#"sns.histplot(data=df, x="score", bins=bins)"#,
            r#"px.histogram(df, x="score", nbins=bins)"#,
            "Write px.histogram(df, ...)",
        ),
        (
            r#"sns.boxplot(y="score", data=df)"#,
            r#"px.box(df, y="score")"#,
            "Write px.box(df, ...)",
        ),
    ] {
        assert_fix(
            rule,
            &format!("{plt}{before}"),
            &format!("{plt}{after}"),
            message,
        );
    }
    for line in [
        r#"plt.plot(df["a"], df["b"], df["a"], df["c"])"#,
        r#"plt.scatter(df["a"], df["b"], **options)"#,
        r#"plt.hist(df["a"], 20)"#,
        r#"plt.hist(df["a"], bins=[0, 1, 5])"#,
        r#"sns.histplot(data=df, x="a", y="b")"#,
        r#"sns.histplot(data=df, x="a", bins="auto")"#,
        "sns.boxplot(data=df, **options)",
        "plt.scatter(df[\"a\"],  # score\n    df[\"b\"])",
    ] {
        assert_manual(rule, &format!("{plt}{line}"));
    }
    for line in [
        r#"plt.scatter([1, 2], df["b"])"#,
        r#"plt.scatter(df["a"], other["b"])"#,
        r#"plt.scatter(df[a], df["b"])"#,
        r#"plt.plot(df["a"])"#,
        r#"plt.barh(df["a"], df["b"])"#,
        r#"ax.scatter(df["a"], df["b"])"#,
        r#"sns.barplot(data=df, x="a", y="b")"#,
        r#"sns.boxplot(df, y="a")"#,
        r#"sns.boxplot(data=load(), y="a")"#,
        r#"df.plot(x="a", y="b")"#,
    ] {
        assert_clean(rule, &format!("{plt}{line}"));
    }
}

#[test]
fn matplotlib_on_frame_adds_the_plotly_import() {
    let rule = "matplotlib-on-frame";
    let source = format!(
        "{IMPORTS}from matplotlib import pyplot as plt\nplt.bar(df[\"a\"], df[\"b\"])\nplt.hist(df[\"a\"])\n"
    );
    let (fixed, count) = apply_fixes(&source, &check(rule, &source), true);
    assert_eq!(count, 2);
    assert_eq!(
        fixed,
        format!(
            "{IMPORTS}from matplotlib import pyplot as plt\nimport plotly.express as px\npx.bar(df, x=\"a\", y=\"b\")\npx.histogram(df, x=\"a\")\n"
        )
    );
    // The name is taken.
    assert_manual(
        rule,
        "import matplotlib.pyplot as plt\npx = 3\nplt.hist(df[\"a\"])",
    );
}

#[test]
fn melt_default_names() {
    let rule = "melt-default-names";
    for line in [
        r#"long = df.melt(id_vars="id")"#,
        "df.melt()",
        r#"df.melt("id", ["a", "b"])"#,
        r#"pd.melt(df, id_vars="id", value_name="sales")"#,
        r#"pd.melt(df, "id", ["a", "b"])"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.melt(id_vars="id", var_name="year")"#,
        r#"df.melt("id", None, "year")"#,
        r#"pd.melt(df, "id", None, "year")"#,
        r#"df.melt(id_vars="id", **names)"#,
        "melt(df)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn merge_asof_unsorted() {
    let rule = "merge-asof-unsorted";
    for (before, after, message) in [
        (
            r#"matched = pd.merge_asof(trades, quotes, on="time")"#,
            r#"matched = pd.merge_asof(trades.sort_values("time"), quotes.sort_values("time"), on="time")"#,
            r#"Write pd.merge_asof(trades.sort_values("time"), quotes.sort_values("time"), on="time")."#,
        ),
        (
            "pd.merge_asof(\n    a if x else b,  # trades\n    (quotes),\n    by=\"s\",\n    on=key,\n)",
            "pd.merge_asof(\n    (a if x else b).sort_values(key),  # trades\n    (quotes).sort_values(key),\n    by=\"s\",\n    on=key,\n)",
            "nothing here sorts them",
        ),
        (
            // Another function sorts its own frames.
            "def f(a):\n    return a.sort_values(\"t\")\ndef g(a, b):\n    return pd.merge_asof(f(a), b, on=\"t\")",
            "def f(a):\n    return a.sort_values(\"t\")\ndef g(a, b):\n    return pd.merge_asof(f(a).sort_values(\"t\"), b.sort_values(\"t\"), on=\"t\")",
            "nothing here sorts them",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"pd.merge_asof(left=trades, right=quotes, on="t")"#,
        r#"pd.merge_asof(trades, right=quotes, on="t")"#,
        r#"pd.merge_asof(trades, quotes, "t")"#,
        r#"pd.merge_asof(trades, quotes, left_on="t", right_on="u")"#,
        "pd.merge_asof(trades, quotes, left_index=True, right_index=True)",
        r#"pd.merge_asof(*frames, on="t")"#,
        "pd.merge_asof(trades, quotes, on=next(keys))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.merge_asof(a.sort_values("t"), b.sort_values("t"), on="t")"#,
        "a = a.sort_index()\npd.merge_asof(a, b, left_index=True, right_index=True)",
        "def f(a):\n    return a.sort_values(\"t\")\npd.merge_asof(f(a), f(b), on=\"t\")",
        r#"other.merge_asof(a, b, on="t")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn merge_indicator_anti_join() {
    let rule = "merge-indicator-anti-join";
    let message = "pandas 3 has anti joins.";
    for (before, after) in [
        (
            "merged = left.merge(right, on=\"key\", how=\"left\", indicator=True)\nunmatched = merged[merged[\"_merge\"] == \"left_only\"]",
            r#"unmatched = left.merge(right, on="key", how="left_anti")"#,
        ),
        (
            "m = pd.merge(left, right, how=\"right\", indicator=True, on=\"key\")\nprint(m.loc[m[\"_merge\"] == \"right_only\"].shape)",
            r#"print(pd.merge(left, right, how="right_anti", on="key").shape)"#,
        ),
        (
            "def f(df, other):\n    m = df.merge(\n        other,\n        on=\"k\",\n        how=\"left\",\n        indicator=True,\n    )\n    return m[m[\"_merge\"] == \"left_only\"]",
            "def f(df, other):\n    return df.merge(other, on=\"k\", how=\"left_anti\")",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    let merge = r#"m = a.merge(b, on="k", how="left", indicator=True)"#;
    for source in [
        r#"m[m["_merge"] == "left_only"]"#.to_string(),
        r#"m["_merge"] != "both""#.to_string(),
        format!("{merge}\nx = m[m[\"_merge\"] != \"both\"]"),
        format!("{merge}\nx = m[m[\"_merge\"] == \"both\"]"),
        format!("{merge}\nx = m[m[\"_merge\"] == \"right_only\"]"),
        format!("{merge}\nx = m.loc[m[\"_merge\"] == \"left_only\", \"k\"]"),
        format!("{merge}\nx = m[m[\"_merge\"] == \"left_only\"]\nprint(m)"),
        format!("{merge}\na = b\nx = m[m[\"_merge\"] == \"left_only\"]"),
        format!("{merge}  # keep\nx = m[m[\"_merge\"] == \"left_only\"]"),
        format!("{merge}\nwhile m[m[\"_merge\"] == \"left_only\"].any():\n    pass"),
        "m = a.merge(b, on=\"k\", how=\"outer\", indicator=True)\nx = m[m[\"_merge\"] == \"left_only\"]".to_string(),
        "m = a.merge(b, on=\"k\", indicator=True)\nx = m[m[\"_merge\"] == \"left_only\"]".to_string(),
    ] {
        assert_manual(rule, &source);
    }
    for line in [
        r#"m["_merge"].value_counts()"#,
        r#"m["_merge"] == side"#,
        r#"m["_merge"] == "other""#,
        r#"m["side"] == "left_only""#,
        r#"m["_merge"].isin(["left_only"])"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn merge_on_both_indexes() {
    let rule = "merge-on-both-indexes";
    for (before, after) in [
        (
            "both = left.merge(right, left_index=True, right_index=True)",
            r#"both = left.join(right, how="inner")"#,
        ),
        (
            r#"left.merge(right, how="outer", left_index=True, right_index=True, validate="1:1")"#,
            r#"left.join(right, how="outer", validate="1:1")"#,
        ),
        (
            "pd.merge(left, right, left_index=True, sort=True, right_index=True)",
            r#"left.join(right, sort=True, how="inner")"#,
        ),
        (
            "pd.merge(left, right, left_index=True, right_index=True, how=how)",
            "left.join(right, how=how)",
        ),
        (
            "pd.merge(a if x else b, right, left_index=True, right_index=True)",
            r#"(a if x else b).join(right, how="inner")"#,
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "A merge on both indexes is a join. Write ",
        );
    }
    for line in [
        r#"left.merge(right, left_index=True, right_index=True, suffixes=("_l", "_r"))"#,
        r#"left.merge(right, "outer", left_index=True, right_index=True)"#,
        "left.merge(right=right, left_index=True, right_index=True)",
        "left.merge(right,  # prices\n    left_index=True, right_index=True)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"left.merge(right, left_on="x", right_index=True)"#,
        "left.merge(right, left_index=True, right_index=False)",
        r#"left.merge(right, on="k")"#,
        r#"pd.merge(left, right, left_index=True, right_index=True, suffixes=("_l", "_r"))"#,
        r#"left.join(right, how="inner")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn merge_without_on() {
    let rule = "merge-without-on";
    for line in [
        r#"joined = left.merge(right, validate="many_to_one")"#,
        r#"left.merge(right, "left")"#,
        "left.merge(right=right)",
        "pd.merge(left, right)",
        r#"pd.merge(left, right, how="outer")"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"left.merge(right, on="k")"#,
        r#"left.merge(right, "left", "k")"#,
        r#"left.merge(right, left_on="a", right_on="b")"#,
        "left.merge(right, left_index=True, right_index=True)",
        r#"left.merge(right, how="cross")"#,
        r#"left.merge(right, "cross")"#,
        r#"pd.merge(left, right, "left", "k")"#,
        r#"pd.merge(left, right, how="cross")"#,
        "left.merge(right, **options)",
        "branch.merge()",
        "import heapq\nheapq.merge(first, second)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn audit5_pandas_regressions() {
    // 1. Token boundary preserved on return[v.upper() for v in df["s"]].
    assert_fix(
        "list-over-column",
        "def f(df):\n    return[v.upper() for v in df[\"s\"]]",
        "def f(df):\n    return df[\"s\"].str.upper().tolist()",
        "list comprehension over a column",
    );

    // 2. Assignment target in merge-indicator-anti-join withholds fix.
    assert_manual(
        "merge-indicator-anti-join",
        "m = left.merge(right, how=\"left\", indicator=True)\nm[m[\"_merge\"] == \"left_only\"] = 0",
    );

    // 3. Required parens preserved in matplotlib-on-frame and merge-on-both-indexes.
    assert_fix(
        "matplotlib-on-frame",
        "import seaborn as sns\nsns.scatterplot(data=df, x=(label := \"a\"), y=\"b\")",
        "import seaborn as sns\nimport plotly.express as px\npx.scatter(df, x=(label := \"a\"), y=\"b\")",
        "plotly",
    );
    assert_fix(
        "merge-on-both-indexes",
        "def f(left):\n    return left.merge((yield), left_index=True, right_index=True)",
        "def f(left):\n    return left.join((yield), how=\"inner\")",
        "join",
    );

    // 4. Explicit line continuation before inline-column-list withholds hoist.
    assert_manual(
        "inline-column-list",
        "if ready: \\\n    x = df[[\"a\", \"b\", \"c\"]]",
    );
}

#[test]
fn mixed_offsets_without_utc() {
    let rule = "mixed-offsets-without-utc";
    let message = "Pass utc=True, then convert with dt.tz_convert.";
    for (before, after) in [
        (
            r#"times = pd.to_datetime(df["time"], format="%Y-%m-%d %H:%M%z")"#,
            r#"times = pd.to_datetime(df["time"], format="%Y-%m-%d %H:%M%z", utc=True)"#,
        ),
        (
            "pd.to_datetime(\n    s,\n    format='%H%z',\n)",
            "pd.to_datetime(\n    s,\n    format='%H%z', utc=True,\n)",
        ),
        (
            "from pandas import to_datetime\nto_datetime(s, format=f\"{day} %H%z\")",
            "from pandas import to_datetime\nto_datetime(s, format=f\"{day} %H%z\", utc=True)",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"pd.to_datetime(s, format="%H%z", **options)"#,
        r#"pd.to_datetime(*parts, format="%H%z")"#,
        "pd.to_datetime(\n    s,  # local\n    format=\"%H%z\")",
        "pd.to_datetime(s, \\\n    format=\"%H%z\")",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.to_datetime(s, format="%H%z", utc=False)"#,
        r#"pd.to_datetime(s, format="%H:%M")"#,
        "pd.to_datetime(s, format=layout)",
        "pd.to_datetime(s)",
        r#"other.to_datetime(s, format="%H%z")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn multiindex_from_tuples() {
    let rule = "multiindex-from-tuples";
    let arrays = "Pass the columns to pd.MultiIndex.from_arrays([...]).";
    let product = "Pass the iterables to pd.MultiIndex.from_product([...]).";
    let pairs = "Pass the two iterables to pd.MultiIndex.from_product([keys, range(3)]).";
    for (before, after, message) in [
        (
            r#"index = pd.MultiIndex.from_tuples(list(zip(df["region"], df["year"])), names=["region", "year"])"#,
            r#"index = pd.MultiIndex.from_arrays([df["region"], df["year"]], names=["region", "year"])"#,
            arrays,
        ),
        (
            "pd.MultiIndex.from_tuples(zip(*columns, strict=True))",
            "pd.MultiIndex.from_arrays([*columns])",
            arrays,
        ),
        (
            "import itertools\npd.MultiIndex.from_tuples(list(itertools.product(a, (b))), names=n)",
            "import itertools\npd.MultiIndex.from_product([a, (b)], names=n)",
            product,
        ),
        (
            "from itertools import product\npd.MultiIndex.from_tuples(product(a, b))",
            "from itertools import product\npd.MultiIndex.from_product([a, b])",
            product,
        ),
        (
            "pd.MultiIndex.from_tuples([(k, n) for k in keys for n in range(3)], names=n)",
            "pd.MultiIndex.from_product([keys, range(3)], names=n)",
            pairs,
        ),
        (
            "pd.MultiIndex.from_tuples([(k, n) for k in keys for n in range(3)])",
            "pd.MultiIndex.from_product([keys, range(3)])",
            pairs,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "pd.MultiIndex.from_tuples(zip(a, b, strict=strict))",
        "pd.MultiIndex.from_tuples(zip(a for a in b))",
        "pd.MultiIndex.from_tuples(zip(\n    a,  # first\n    b))",
        "pd.MultiIndex.from_tuples(zip())",
        // `from_arrays` and `from_product` refuse a text.
        r#"pd.MultiIndex.from_tuples(zip("ab", values))"#,
        r#"pd.MultiIndex.from_tuples([(k, n) for k in "ab" for n in numbers])"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.MultiIndex.from_tuples([("a", 1), ("b", 2)])"#,
        "pd.MultiIndex.from_tuples(pairs)",
        "import itertools\npd.MultiIndex.from_tuples(itertools.product(a, repeat=2))",
        "pd.MultiIndex.from_tuples([(n, k) for k in keys for n in numbers])",
        "pd.MultiIndex.from_tuples([(k, n) for k in keys for n in table[k]])",
        "pd.MultiIndex.from_tuples([(k, n) for k in keys for n in numbers if n])",
        "zip = other\npd.MultiIndex.from_tuples(zip(a, b))",
        "Other.MultiIndex.from_tuples(zip(a, b))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn named_agg_lambda() {
    let rule = "named-agg-lambda";
    let message = "This lambda runs in Python once per group.";
    for (before, after) in [
        (
            r#"df.groupby("region").agg(share=("load", lambda v: (v <= 1).mean()))"#,
            r#"df.assign(share=df["load"] <= 1).groupby("region").agg(share=("share", "mean"))"#,
        ),
        (
            r#"self.df.groupby(["a", "b"], sort=False).aggregate(load=("load", lambda v: (np.log(v) * 2).sum()), n=("k", "size"))"#,
            r#"self.df.assign(load=np.log(self.df["load"]) * 2).groupby(["a", "b"], sort=False).aggregate(load=("load", "sum"), n=("k", "size"))"#,
        ),
        (
            r#"g.agg(low=("b", lambda v: v.min()))"#,
            r#"g.agg(low=("b", "min"))"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df.groupby("k").agg(rmse=("error", lambda e: np.sqrt((e**2).mean())))"#,
        r#"df.groupby("k").agg(spread=("b", lambda v: v.max() - v.min()))"#,
        r#"df.groupby("k").agg(top=("b", lambda v: (v - v.mean()).max()))"#,
        r#"df.groupby("k").agg(top=("b", lambda v: (v > 1).quantile()))"#,
        // The groupby or the frame is written elsewhere, or a key can have the new name.
        r#"g.agg(share=("load", lambda v: (v <= 1).mean()))"#,
        r#"load().groupby("k").agg(share=("load", lambda v: (v <= 1).mean()))"#,
        r#"df.groupby(keys).agg(share=("load", lambda v: (v <= 1).mean()))"#,
        r#"df.groupby("share").agg(share=("load", lambda v: (v <= 1).mean()))"#,
        r#"df.groupby("k").agg(share=("load", lambda v: (v <= 1).mean()), n=("share", "sum"))"#,
        "df.groupby(\"k\").agg(share=(\"load\", lambda v: (  # low\n    v <= 1).mean()))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.groupby("k")["b"].agg(lambda v: v.max() - v.min())"#,
        r#"df.groupby("k").agg({"b": lambda v: v.max()})"#,
        r#"df.groupby("k").agg(b=("b", "max"))"#,
        r#"df.groupby("k").apply(low=("b", lambda v: v.min()))"#,
    ] {
        assert_clean(rule, line);
    }

    // Each pass adds one column, and the second goes into the same `assign`.
    let mut source = format!(
        "{IMPORTS}df.groupby(\"k\").agg(low=(\"a\", lambda v: (v < 1).mean()), high=(\"b\", lambda v: (v > 9).sum()))\n"
    );
    for _ in 0..2 {
        source = apply_fixes(&source, &check(rule, &source), true).0;
    }
    assert_eq!(
        source,
        format!(
            "{IMPORTS}df.assign(low=df[\"a\"] < 1, high=df[\"b\"] > 9).groupby(\"k\").agg(low=(\"low\", \"mean\"), high=(\"high\", \"sum\"))\n"
        )
    );
}

#[test]
fn nested_np_where() {
    let rule = "nested-np-where";
    let message = "Use Series.case_when, or pd.cut for numeric bins.";
    for (before, after) in [
        (
            r#"band = np.where(df["load"] < 20, "low", np.where(df["load"] < 70, "mid", "high"))"#,
            r#"band = pd.Series("high", index=df.index).case_when([(df["load"] < 20, "low"), (df["load"] < 70, "mid")])"#,
        ),
        (
            "a = df[\"a\"]\nb = np.where((a < 2) & ~a.isna(), 0, (np.where(a.isin(x), (1), 2)))",
            "a = df[\"a\"]\nb = pd.Series(2, index=a.index).case_when([((a < 2) & ~a.isna(), 0), (a.isin(x), (1))])",
        ),
        (
            r#"np.where(df["s"].str.startswith("a"), 1, np.where(5 > df["n"], df["m"], 3)).sum()"#,
            r#"pd.Series(3, index=df.index).case_when([(df["s"].str.startswith("a"), 1), (5 > df["n"], df["m"])]).sum()"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        // An array has no index, and two frames can have different ones.
        r#"np.where(x < 20, "low", np.where(x < 70, "mid", "high"))"#,
        "x = df[\"a\"].to_numpy()\nnp.where(x < 20, 1, np.where(x < 70, 2, 3))",
        r#"np.where(df["a"] < 20, 1, np.where(other["a"] < 70, 2, 3))"#,
        r#"np.where(df["a"] < 20, np.where(df["a"] < 10, 1, 2), 3)"#,
        r#"np.where(df["a"] < 20, 1, np.where(df["a"] < 70, 1 + np.where(df["b"] > 1, 2, 3), 4))"#,
        "np.where(df[\"a\"] < 20, 1,  # low\n    np.where(df[\"a\"] < 70, 2, 3))",
    ] {
        assert!(
            check(rule, &format!("{IMPORTS}{line}\n"))
                .iter()
                .all(|diagnostic| diagnostic.fix.is_none()),
            "{line}"
        );
        assert_eq!(
            check(rule, &format!("{IMPORTS}{line}\n")).len(),
            1,
            "{line}"
        );
    }
    // Both the outer and the middle call hold another one, and the outer fix replaces them all.
    let source = format!(
        "{IMPORTS}np.where(df[\"a\"] < 1, 1, np.where(df[\"a\"] < 2, 2, np.where(df[\"a\"] < 3, 3, 4)))\n"
    );
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 2);
    assert!(
        apply_fixes(&source, &diagnostics, true).0.ends_with(
            "pd.Series(4, index=df.index).case_when([(df[\"a\"] < 1, 1), (df[\"a\"] < 2, 2), (df[\"a\"] < 3, 3)])\n"
        )
    );
    for line in [
        r#"np.where(df["a"] < 20, "low", "high")"#,
        "np.where(np.where(a))",
        "np.where(a, 1, np.log(np.where(b, 2, 3)))",
        "other.where(a, 1, other.where(b, 2, 3))",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn numpy_round_trip() {
    let rule = "numpy-round-trip";
    assert_fix(
        rule,
        r#"@case
def with_share(rows):
    load = rows["load"].to_numpy()
    total = rows.groupby("region")["load"].transform("sum").to_numpy()
    unit = rows["unit_mw"].to_numpy()
    rows["share"] = load / total * unit
    return rows"#,
        r#"@case
def with_share(rows):
    load = rows["load"]
    total = rows.groupby("region")["load"].transform("sum")
    unit = rows["unit_mw"]
    rows["share"] = load / total * unit
    return rows"#,
        "This function takes columns out with to_numpy three times or more",
    );
    let arrays = "    a = df[\"a\"].to_numpy()\n    b = df[\"b\"].to_numpy()\n    c = df[\"c\"].to_numpy()\n";
    for source in [
        format!("def f(df):\n{arrays}    df[\"d\"] = np.cumsum(a) + b + c"),
        format!("def f(df):\n{arrays}    df[\"d\"] = a + b + c\n    return a"),
        format!("def f(df, out):\n{arrays}    out[\"d\"] = a + b + c"),
        format!("def f(df):\n{arrays}    a = a[::-1]\n    df[\"d\"] = a + b + c"),
        format!("def f(df):\n{arrays}    df = df.sort_values(\"a\")\n    df[\"d\"] = a + b + c"),
        "def f(df):\n    df[\"d\"] = df[\"a\"].to_numpy() + df[\"b\"].to_numpy() + df[\"c\"].to_numpy()".to_string(),
        "def f(df):\n    a = df[\"a\"].to_numpy(copy=True)\n    b = df[\"b\"].to_numpy()\n    c = df[\"c\"].to_numpy()\n    df[\"d\"] = a + b + c".to_string(),
    ] {
        assert_manual(rule, &source);
    }
    for source in [
        format!("def f(df):\n{arrays}    return a + b + c"),
        format!(
            "def f(df):\n{arrays}    result = {{}}\n    result[\"d\"] = a + b + c\n    return result"
        ),
        format!("def f(df):\n{arrays}    df[name] = a + b + c"),
        "def f(df):\n    df[\"d\"] = df[\"a\"].to_numpy() + df[\"b\"].to_numpy()".to_string(),
    ] {
        assert_clean(rule, &source);
    }
    // The report starts at `def` and not at the decorator.
    let source = format!("{IMPORTS}@case\nasync def f(df):\n{arrays}    df[\"d\"] = a + b + c\n");
    let start = usize::from(check(rule, &source)[0].range.start());
    assert!(source[start..].starts_with("async def f"));
}

#[test]
fn object_dates() {
    let rule = "object-dates";
    for (before, after) in [
        (
            r#"days = df["time"].dt.date"#,
            r#"days = df["time"].dt.normalize()"#,
        ),
        (
            r#"df.groupby(df["time"].dt.date).size()"#,
            r#"df.groupby(df["time"].dt.normalize()).size()"#,
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "dt.date makes a column of Python objects.",
        );
    }
    assert_manual(rule, r#"df["time"].dt.time"#);
    for line in [
        r#"df["time"].dt.date == day"#,
        r#"df[day <= (df["time"].dt.date)]"#,
        r#"pl.col("time").dt.date()"#,
        r#"df["time"].dt.normalize()"#,
        "dt.date",
        "event.date",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn object_dtype_check() {
    let rule = "object-dtype-check";
    let first = |line: &str| {
        check(rule, &format!("{IMPORTS}{line}\n"))[0]
            .message
            .clone()
    };
    for (line, message) in [
        (
            r#"is_text = df["name"].dtype == object"#,
            r#"so this comparison with object is False for them. Write pd.api.types.is_string_dtype(df["name"])."#,
        ),
        (
            r#"s.dtype != np.dtype("O")"#,
            "so this comparison with object is True for them. Write not pd.api.types.is_string_dtype(s).",
        ),
        (
            "df.dtypes == 'O'",
            "so comparing dtypes with object leaves them out.",
        ),
        (
            "df.dtypes != np.object_",
            "so comparing dtypes with object leaves them out.",
        ),
        (
            "pd.api.types.is_object_dtype(s)",
            "so is_object_dtype is False for them. Write pd.api.types.is_string_dtype(s).",
        ),
        (
            r#"s.dtype in ("object", "category")"#,
            "so this test against object leaves them out.",
        ),
        (
            "s.dtype not in [object]",
            "so this test against object leaves them out.",
        ),
        (
            r#"s.dtype.name in {"O"}"#,
            "so this test against object leaves them out.",
        ),
        (
            r#"s.dtype.name == "object""#,
            "so this test against object is False for them. Write pd.api.types.is_string_dtype(s).",
        ),
        (
            r#"s.dtype.name != "object""#,
            "so this test against object is True for them. Write not pd.api.types.is_string_dtype(s).",
        ),
        (
            r#"df.select_dtypes(["number", kind("object")])"#,
            r#"Write ["object", "str"] to keep selecting both"#,
        ),
        (
            r#"df.select_dtypes("object" if old else "number", "bool")"#,
            r#"Write ["object", "str"] to keep selecting both"#,
        ),
        (
            "from pandas.api.types import is_object_dtype\nis_object_dtype(s)",
            "so is_object_dtype is False for them.",
        ),
    ] {
        assert_manual(rule, line);
        assert!(first(line).contains(message), "{line}: {}", first(line));
    }
    let both = r#"Write ["object", "str"] to keep selecting both"#;
    let beside = r#"Write "str" beside object to keep selecting both"#;
    for (before, after, message) in [
        (
            r#"df.select_dtypes(include="object")"#,
            r#"df.select_dtypes(include=["object", "str"])"#,
            both,
        ),
        (
            r#"df.select_dtypes(exclude=[object, "category"])"#,
            r#"df.select_dtypes(exclude=[object, "str", "category"])"#,
            r#"Write object, "str" to keep selecting both"#,
        ),
        (
            "df.select_dtypes(np.object_)",
            r#"df.select_dtypes(["object", "str"])"#,
            both,
        ),
        (
            r#"df.select_dtypes("O", "number")"#,
            r#"df.select_dtypes(["object", "str"], "number")"#,
            both,
        ),
        (
            r#"df.select_dtypes(["category", "object"])"#,
            r#"df.select_dtypes(["category", "object", "str"])"#,
            beside,
        ),
        (
            r#"df.select_dtypes(("object",), "number")"#,
            r#"df.select_dtypes(("object", "str",), "number")"#,
            beside,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df.select_dtypes(["object", "str"])"#,
        r#"df.select_dtypes(include=["object", "string"])"#,
        r#"df.select_dtypes("number")"#,
        r#"s.dtype.kind == "O""#,
        r#"s.dtype in ("int64", "float64")"#,
        r#"s.dtype.name not in ("object", "category")"#,
        r#"s.dtype.name == "O""#,
        "object = 1\ns.dtype == object",
        "is_object_dtype(s)",
        "if s.dtype == object or pd.api.types.is_string_dtype(s):\n    pass",
        "if x:\n    if s.dtype.name == \"object\":\n        pass\nelif \"str\" in names:\n    pass",
    ] {
        assert_clean(rule, line);
    }
    // A guard outside the function says nothing about the test in it.
    assert_manual(
        rule,
        "if \"str\" in names:\n    def f(s):\n        return s.dtype == object",
    );
}

#[test]
fn pickle_or_hdf_storage() {
    let rule = "pickle-or-hdf-storage";
    let apply = |source: &str| {
        let source = format!("{IMPORTS}{source}\n");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 2, "{source}");
        let fixed = apply_fixes(&source, &diagnostics, true).0;
        fixed[IMPORTS.len()..].trim_end().to_string()
    };
    for (before, after) in [
        (
            "df.to_pickle(\"clean.pkl\")\nagain = pd.read_pickle(\"clean.pkl\")",
            "df.to_parquet(\"clean.parquet\")\nagain = pd.read_parquet(\"clean.parquet\")",
        ),
        (
            "def f(df):\n    path = FOLDER / \"clean.pickle\"\n    df.to_pickle(path)\n    return pd.read_pickle(path)",
            "def f(df):\n    path = FOLDER / \"clean.parquet\"\n    df.to_parquet(path)\n    return pd.read_parquet(path)",
        ),
        (
            "df.to_hdf(\"a.h5\", key=\"frame\")\npd.read_hdf(\"a.h5\", key=\"frame\")",
            "df.to_parquet(\"a.parquet\")\npd.read_parquet(\"a.parquet\")",
        ),
    ] {
        assert_eq!(apply(before), after);
    }
    for source in [
        // Another key, another option, a column, an unknown suffix or another use of the file.
        "df.to_hdf(\"a.h5\", key=\"x\")\npd.read_hdf(\"a.h5\", key=\"y\")",
        "df.to_pickle(\"a.pkl\", protocol=4)\npd.read_pickle(\"a.pkl\")",
        "df[\"a\"].to_pickle(\"a.pkl\")\npd.read_pickle(\"a.pkl\")",
        "df.to_pickle(\"a.pkl.gz\")\npd.read_pickle(\"a.pkl.gz\")",
        "df.to_pickle(\"a.pkl\")\npd.read_pickle(\"a.pkl\")\nopen(\"a.pkl\")",
    ] {
        assert_eq!(apply(source), source);
    }
    for line in [
        "df.to_pickle(path)",
        "pd.read_pickle(path)",
        "from pandas import read_pickle\nread_pickle(path)",
    ] {
        assert_manual(rule, line);
        assert!(
            check(rule, &format!("{IMPORTS}{line}\n"))[0]
                .message
                .starts_with("read_pickle runs what the file tells it to call")
        );
    }
    for line in [
        r#"df.to_hdf(path, key="x")"#,
        "pd.read_hdf(path)",
        "with pd.HDFStore(path) as store:\n    pass",
    ] {
        assert_manual(rule, line);
        assert!(
            check(rule, &format!("{IMPORTS}{line}\n"))[0]
                .message
                .starts_with("HDF needs the PyTables package")
        );
    }
    for line in [
        "df.to_parquet(path)",
        "other.read_pickle(path)",
        "HDFStore(path)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn pivot_table_default_mean() {
    let rule = "pivot-table-default-mean";
    for (before, after) in [
        (
            r#"table = df.pivot_table(index="city", columns="year", values="sold")"#,
            r#"table = df.pivot_table(index="city", columns="year", values="sold", aggfunc="mean")"#,
        ),
        ("df.pivot_table()", r#"df.pivot_table(aggfunc="mean")"#),
        (
            "pd.pivot_table(\n    df,\n    index=\"city\",  # rows\n)",
            "pd.pivot_table(\n    df,\n    index=\"city\", aggfunc=\"mean\",  # rows\n)",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "takes the mean of the rows that share a cell",
        );
    }
    for line in [
        r#"df.pivot_table(index="city", aggfunc="sum")"#,
        r#"df.pivot_table("sold", "city", "year", "sum")"#,
        "df.pivot_table(**options)",
        "df.pivot_table(*options)",
        r#"df.pivot(index="city", columns="year")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn plot_kind_argument() {
    let rule = "plot-kind-argument";
    // Proven pandas receivers get a Safe fix.
    for (before, after) in [
        (
            "df = pd.DataFrame(data)\ndf.plot(kind=\"bar\", x=\"team\", y=\"score\")",
            "df = pd.DataFrame(data)\ndf.plot.bar(x=\"team\", y=\"score\")",
        ),
        (
            "df = pd.read_csv(path)\ndf[\"a\"].plot(kind=\"hist\")",
            "df = pd.read_csv(path)\ndf[\"a\"].plot.hist()",
        ),
    ] {
        let source = format!("{IMPORTS}{before}\n");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert_eq!(
            apply_fixes(&source, &diagnostics, false).0,
            format!("{IMPORTS}{after}\n")
        );
    }
    // Unverified receivers get an Unsafe fix (not applied under safe-only `--fix`).
    for (before, after) in [
        (
            r#"df.plot(kind="bar", x="team", y="score")"#,
            r#"df.plot.bar(x="team", y="score")"#,
        ),
        (
            "df.plot(\n    x=\"team\",\n    kind='line',\n)",
            "df.plot.line(\n    x=\"team\",\n)",
        ),
        (r#"df["a"].plot(kind="hist")"#, r#"df["a"].plot.hist()"#),
        (
            r#"df.plot("team", "score", kind="scatter")"#,
            r#"df.plot.scatter("team", "score")"#,
        ),
        ("df.plot(kind=\"pie\", **options)", "df.plot.pie(**options)"),
    ] {
        let source = format!("{IMPORTS}{before}\n");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert!(
            diagnostics[0]
                .message
                .contains("(...), which draws the same figure.")
        );
        assert_eq!(apply_fixes(&source, &diagnostics, false).1, 0, "{before}");
        assert_eq!(
            apply_fixes(&source, &diagnostics, true).0,
            format!("{IMPORTS}{after}\n")
        );
    }
    // `plot.hist` takes `by` first, and `plot` takes `x`.
    assert_manual(rule, r#"df.plot("team", kind="hist")"#);
    assert_manual(
        rule,
        "df.plot(\n    x=\"team\",\n    kind=  # bars\n    \"bar\",\n)",
    );
    for line in [
        r#"df.plot(kind="violin", y="score")"#,
        "df.plot(kind=kind)",
        r#"df.plot(x="team")"#,
        r#"df.plot.bar(x="team")"#,
        r#"plot(kind="bar")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn positional_key_on_labels() {
    let rule = "positional-key-on-labels";
    for (before, after, message) in [
        (
            r#"top = df["region"].value_counts()[0]"#,
            r#"top = df["region"].value_counts().iloc[0]"#,
            "For the count at that position write .iloc[0].",
        ),
        (
            "s.value_counts(normalize=True)[-1]",
            "s.value_counts(normalize=True).iloc[-1]",
            "write .iloc[-1].",
        ),
        (
            "first = df.iloc[0][0]",
            "first = df.iloc[0, 0]",
            "Write df.iloc[0, 0].",
        ),
        (
            "(df.iloc[(i)])[(1)]",
            "df.iloc[(i), 1]",
            "Write df.iloc[(i), 1].",
        ),
        ("df.iloc[-1][2]", "df.iloc[-1, 2]", "Write df.iloc[-1, 2]."),
        (
            "df.dtypes[0]",
            "df.dtypes.iloc[0]",
            "Write df.dtypes.iloc[0].",
        ),
        (
            "(df.isna().sum())[1]",
            "(df.isna().sum()).iloc[1]",
            "Write df.isna().sum().iloc[1].",
        ),
        (
            "df.mean()[-1]",
            "df.mean().iloc[-1]",
            "Write df.mean().iloc[-1].",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "df.iloc[\n    0  # first\n][1]");
    for line in [
        r#"s.value_counts()["x"]"#,
        "s.value_counts()[key]",
        "s.value_counts().iloc[0]",
        r#"df.iloc[:5]["a"]"#,
        "df.iloc[:5][0]",
        "df.iloc[0, 1][0]",
        "df.to_numpy().sum(axis=0)[0]",
        "df.sum()[0:2]",
        "rows[0]",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn query_string() {
    let rule = "query-string";
    let message = "A query string hides column names";
    for (before, after) in [
        (
            r#"selected = df.query("load > 50 and wind < 3")"#,
            r#"selected = df.loc[(pd.col("load") > 50) & (pd.col("wind") < 3)]"#,
        ),
        (
            r#"df.query("not (a == 'x' or b != -1.5) and flag").copy()"#,
            r#"df.loc[~((pd.col("a") == 'x') | (pd.col("b") != -1.5)) & pd.col("flag")].copy()"#,
        ),
        (
            r#"df.query(" (a > 1) & (b * (c + 1) >= 2) ")"#,
            r#"df.loc[(pd.col("a") > 1) & (pd.col("b") * (pd.col("c") + 1) >= 2)]"#,
        ),
        (r#"df.query("~a")"#, r#"df.loc[~pd.col("a")]"#),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df.query("a > @limit")"#,
        r#"df.query(f"a > {limit}")"#,
        r#"df.query("1 < a < 5")"#,
        // The query language gives `&` the precedence of `and`.
        r#"df.query("a > 1 & b < 2")"#,
        r#"df.query("a in [1, 2]")"#,
        r#"df.query("`my column` > 1")"#,
        r#"df.query("index > 1")"#,
        r#"df.query("name.str.startswith('a')")"#,
        r#"df.query("a")"#,
        "df.query(  # rows\n    \"a > 1\")",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"conn.query("SELECT a FROM b")"#,
        r#"conn.query("""
            with x as (select 1)
        """)"#,
        r#"conn.query(r"Drop table a")"#,
        "df.query(conditions)",
        r#"df.query("a > 1", inplace=True)"#,
    ] {
        assert_clean(rule, line);
    }
    assert_fix(
        rule,
        r#"df.query("selected > 1")"#,
        r#"df.loc[pd.col("selected") > 1]"#,
        message,
    );
}

#[test]
fn range_mask() {
    let rule = "range-mask";
    for (before, after) in [
        (
            r#"inside = (df["load"] >= 10) & (df["load"] <= 20)"#,
            r#"inside = df["load"].between(10, 20)"#,
        ),
        (
            "x = (df.a >= low) & (df.a < (yield))",
            "x = df.a.between(low, (yield), inclusive=\"left\")",
        ),
        (
            r#"df[(df["a"] > 1) & (df["a"] <= 2)]"#,
            r#"df[df["a"].between(1, 2, inclusive="right")]"#,
        ),
        (
            r#"(df["a"] > 1) & (df["a"] < 2) & other"#,
            r#"df["a"].between(1, 2, inclusive="neither") & other"#,
        ),
    ] {
        let (before, after) = if before.contains("yield") {
            (
                format!("def f(df, low):\n    {before}"),
                format!("def f(df, low):\n    {after}"),
            )
        } else {
            (before.to_string(), after.to_string())
        };
        assert_fix(
            rule,
            &before,
            &after,
            "between() states the range once. Write ",
        );
    }
    assert_manual(rule, r#"(next(f)["a"] >= 1) & (next(f)["a"] <= 2)"#);
    assert_manual(rule, "(df[\"a\"] >= 1) & (  # high\n    df[\"a\"] <= 2)");
    for line in [
        "(x >= 1) & (x <= 2)",
        r#"(df["a"] >= 1) & (df["b"] <= 2)"#,
        r#"(df["a"] <= 2) & (df["a"] >= 1)"#,
        r#"(df["a"] >= 1) | (df["a"] <= 2)"#,
        r#"(df["a"] >= 1) & (df["a"] == 2)"#,
        "(df.index >= 1) & (df.index <= 2)",
        "(df.index.hour >= 1) & (df.index.hour <= 2)",
        r#"(df["a"].values >= 1) & (df["a"].values <= 2)"#,
        "(columns[0] >= 1) & (columns[0] <= 2)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn read_csv_converters() {
    let rule = "read-csv-converters";
    let message = "converters calls a Python function once per value.";
    for (before, after) in [
        (
            r#"df = pd.read_csv(path, converters={"price": float, "name": str.strip})"#,
            "df = pd.read_csv(path, dtype={\"price\": float})\ndf[\"name\"] = df[\"name\"].str.strip()",
        ),
        (
            r#"return_value = f(pd.read_table(path, converters={"a": int, "b": str}))"#,
            r#"return_value = f(pd.read_table(path, dtype={"a": int, "b": str}))"#,
        ),
        (
            "def f():\n    df = pd.read_csv(path, converters={\"a\": str.lower}, nrows=3)  # head\n    return df",
            "def f():\n    df = pd.read_csv(path, nrows=3)  # head\n    df[\"a\"] = df[\"a\"].str.lower()\n    return df",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df = pd.read_csv(path, converters={"a": parse})"#,
        r#"df = pd.read_csv(path, converters={"a": bool})"#,
        "df = pd.read_csv(path, converters={0: float})",
        "df = pd.read_csv(path, converters=converters)",
        r#"df = pd.read_csv(path, converters={"a": float}, dtype={"b": int})"#,
        r#"df = pd.read_csv(path, converters={"a": float}, **options)"#,
        r#"df = pd.read_csv(path, converters={"a": str.strip}, chunksize=10)"#,
        r#"print(pd.read_csv(path, converters={"a": str.strip}))"#,
        r#"df = pd.read_csv(path, converters={"a": str.strip}); print(df)"#,
        r#"if x: df = pd.read_csv(path, converters={"a": str.strip})"#,
        "df = pd.read_csv(path, converters={\"a\": float  # price\n})",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"pd.read_csv(path, dtype={"a": float})"#,
        r#"pd.read_excel(path, converters={"a": float})"#,
        r#"other.read_csv(path, converters={"a": float})"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn read_csv_slow_option() {
    let rule = "read-csv-slow-option";
    for (before, after) in [
        (
            r#"df = pd.read_csv(path, engine="python")"#,
            "df = pd.read_csv(path)",
        ),
        (
            r#"pd.read_table(engine="python", filepath_or_buffer=path)"#,
            "pd.read_table(filepath_or_buffer=path)",
        ),
        (
            "pd.read_csv(path, sep=\"\\t\", engine='python', nrows=3)",
            "pd.read_csv(path, sep=\"\\t\", nrows=3)",
        ),
        (
            r#"pd.read_csv(path, engine="python", sep=r"\s+")"#,
            r#"pd.read_csv(path, sep=r"\s+")"#,
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "engine=\"python\" reads the file on one thread",
        );
    }
    for (line, message) in [
        (
            "pd.read_csv(path, low_memory=False)",
            "low_memory=False reads the whole file",
        ),
        (
            "pd.read_table(path, low_memory=False)",
            "low_memory=False reads the whole file",
        ),
        (
            "pd.read_csv(path, sep=None)",
            "sep=None makes read_csv guess the separator",
        ),
        (
            "pd.read_csv(path, delimiter=None)",
            "sep=None makes read_csv guess the separator",
        ),
        (
            "pd.read_csv(path,  # rows\n    engine=\"python\")",
            "engine=\"python\" reads the file on one thread",
        ),
    ] {
        assert_manual(rule, line);
        assert!(
            check(rule, &format!("{IMPORTS}{line}\n"))[0]
                .message
                .starts_with(message)
        );
    }
    let all = "pd.read_csv(path, sep=None, engine=\"python\", low_memory=False)";
    assert_eq!(check(rule, &format!("{IMPORTS}{all}\n")).len(), 3);
    for line in [
        r#"pd.read_csv(path, engine="python", skipfooter=1)"#,
        r#"pd.read_csv(path, engine="python", sep="::")"#,
        r#"pd.read_csv(path, engine="python", delimiter=r"\s*,\s*")"#,
        r#"pd.read_csv(path, engine="pyarrow")"#,
        "pd.read_csv(path, low_memory=True)",
        "pd.read_table(path, sep=None)",
        r#"other.read_csv(path, engine="python")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn read_json_lines_engine() {
    let rule = "read-json-lines-engine";
    for (before, after) in [
        (
            "df = pd.read_json(path, lines=True)",
            "df = pd.read_json(path, lines=True, engine=\"pyarrow\")",
        ),
        (
            "pd.read_json(\n    path,\n    lines=True,  # one record per line\n)",
            "pd.read_json(\n    path,\n    lines=True, engine=\"pyarrow\",  # one record per line\n)",
        ),
    ] {
        assert_fix(rule, before, after, "Pass engine=\"pyarrow\" to parse");
    }
    for line in [
        "pd.read_json(path, lines=True, **options)",
        "import json\npd.DataFrame([json.loads(line) for line in f])",
        "import json\npd.DataFrame(json.loads(line) for line in f)",
        "import json\npd.DataFrame([json.loads(line) for line in f], columns=names)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "pd.read_json(path)",
        "pd.read_json(path, lines=False)",
        "pd.read_json(path, lines=True, engine=\"ujson\")",
        "pd.read_json(path, lines=True, chunksize=100)",
        "pd.read_json(path, lines=True, nrows=100)",
        "import io\npd.read_json(io.StringIO(text), lines=True)",
        "import io\nbuffer = io.StringIO(text)\npd.read_json(buffer, lines=True)",
        "other.read_json(path, lines=True)",
        "import json\npd.DataFrame([json.loads(line) for line in f if line])",
        "import json\npd.DataFrame([json.loads(line)[\"a\"] for line in f])",
        "import json\npd.DataFrame([json.loads(text) for line in f])",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn read_parquet_all_columns() {
    let rule = "read-parquet-all-columns";
    for (before, after, message) in [
        (
            r#"prices = pd.read_parquet(path)[["id", "price"]]"#,
            r#"prices = pd.read_parquet(path, columns=["id", "price"])"#,
            r#"keeps ["id", "price"]. Pass columns=["id", "price"] to read_parquet"#,
        ),
        (
            r#"price = pd.read_parquet(path, engine="pyarrow",)["price"]"#,
            r#"price = pd.read_parquet(path, engine="pyarrow", columns=["price"],)["price"]"#,
            r#"keeps "price". Pass columns=["price"] to read_parquet"#,
        ),
        (
            r#"(pd.read_parquet(path))[["id"]].sum()"#,
            r#"(pd.read_parquet(path, columns=["id"])).sum()"#,
            "returned an equal frame",
        ),
    ] {
        let source = format!("{IMPORTS}{before}\n");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert!(diagnostics[0].message.contains(message), "{before}");
        // The fix is safe for lists and literal scalar labels.
        let (fixed, applied) = apply_fixes(&source, &diagnostics, false);
        assert_eq!((fixed, applied), (format!("{IMPORTS}{after}\n"), 1));
        assert_clean(rule, after);
    }
    // Scalar f-string labels are evaluated twice so the fix is Unsafe.
    assert_fix(
        rule,
        r#"pd.read_parquet(path)[f"{name}_x"]"#,
        r#"pd.read_parquet(path, columns=[f"{name}_x"])[f"{name}_x"]"#,
        "returned an equal column",
    );
    for line in [
        r#"pd.read_parquet(path, **options)[["id"]]"#,
        r#"pd.read_parquet(path)[["id", "id"]]"#,
        r#"pd.read_parquet(path)[f"{next(names)}"]"#,
        "pd.read_parquet(path)[[\n    \"id\",  # key\n]]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "pd.read_parquet(path)[names]",
        "pd.read_parquet(path)[[]]",
        r#"pd.read_parquet(path)[["id", name]]"#,
        r#"pd.read_parquet(path)[["id", *names]]"#,
        r#"pd.read_parquet(path)[lambda d: d["id"] < 10]"#,
        r#"pd.read_parquet(path, columns=["id", "price"])[["id"]]"#,
        r#"pd.read_parquet(path, "pyarrow", ["id", "price"])[["id"]]"#,
        r#"other.read_parquet(path)[["id"]]"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn read_parquet_then_filter() {
    let rule = "read-parquet-then-filter";
    for (before, after) in [
        (
            "df = pd.read_parquet(path)\ndf = df[df[\"id\"] >= 900_000]",
            "df = pd.read_parquet(path, engine=\"pyarrow\", filters=[(\"id\", \">=\", 900_000)])",
        ),
        (
            "def f(self):\n    self.df = pd.read_parquet(path)\n    self.df = self.df[self.df[\"id\"] >= 5]  # new\n    return 1",
            "def f(self):\n    self.df = pd.read_parquet(path, engine=\"pyarrow\", filters=[(\"id\", \">=\", 5)])  # new\n    return 1",
        ),
    ] {
        assert_fix(rule, before, after, "so PyArrow can skip row groups");
    }
    for test in [
        r#"df["id"] > 5"#,
        r#"df["id"] < 5"#,
        r#"df["id"] <= 5"#,
        r#"df["id"] == 5"#,
        r#"df["id"] != 5"#,
        r#"df["id"] >= 5.5"#,
        r#"df["id"] >= low"#,
        r#"df["id"].isin(wanted)"#,
    ] {
        let line = format!("df = pd.read_parquet(path)\ndf = df[{test}]");
        assert_manual(rule, &line);
        let message = &check(rule, &format!("{IMPORTS}{line}\n"))[0].message;
        assert!(message.contains("as in filters=[(\"id\", \">=\", 900000)]"));
    }
    for line in [
        "df = pd.read_parquet(path, engine=\"pyarrow\")\ndf = df[df[\"id\"] >= 5]",
        "df = pd.read_parquet(path)  # all rows\ndf = df[df[\"id\"] >= 5]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "df = pd.read_parquet(path, filters=rows)\ndf = df[df[\"id\"] >= 5]",
        "df = pd.read_parquet(path)\nprint(df)\ndf = df[df[\"id\"] >= 5]",
        "df = pd.read_parquet(path)\nlate = df[df[\"id\"] >= 5]",
        "df = pd.read_parquet(path)\ndf = df[other[\"id\"] >= 5]",
        "df = pd.read_parquet(path)\ndf = df[df[\"id\"] >= df[\"low\"]]",
        "df = pd.read_parquet(path)\ndf = df[df[name] >= 5]",
        "df = pd.read_parquet(path)\ndf = df[(df[\"id\"] >= 5) & (df[\"id\"] < 9)]",
        "df = pd.read_csv(path)\ndf = df[df[\"id\"] >= 5]",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn read_then_head() {
    let rule = "read-then-head";
    for (before, after, message) in [
        (
            "sample = pd.read_csv(path).head(1000)",
            "sample = pd.read_csv(path, nrows=1000)",
            "keeps 1000 rows. Pass nrows=1000 to read_csv.",
        ),
        (
            "pd.read_csv(path).head(n=(count))",
            "pd.read_csv(path, nrows=(count))",
            "Pass nrows=(count) to read_csv.",
        ),
        (
            "pd.read_csv(path, sep=\";\",).head()",
            "pd.read_csv(path, sep=\";\", nrows=5,)",
            "keeps the first 5 rows. Write pd.read_csv(path, sep=\";\", nrows=5).",
        ),
        (
            "(pd.read_csv(path)).iloc[:10].sum()",
            "(pd.read_csv(path, nrows=10)).sum()",
            "keeps the first 10 rows. Write pd.read_csv(path, nrows=10).",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "pd.read_csv(path).iloc[:count]",
        "pd.read_csv(path, **options).head()",
        "pd.read_csv(path, skipfooter=1).head()",
        "pd.read_csv(path).head(  # rows\n    3)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "pd.read_csv(path, nrows=9).head(3)",
        "pd.read_csv(path, chunksize=9).head()",
        "pd.read_csv(path, iterator=True).head()",
        "pd.read_csv(path).tail(3)",
        "pd.read_csv(path).head(-3)",
        "pd.read_csv(path).iloc[:-3]",
        "pd.read_csv(path).iloc[1:3]",
        "pd.read_csv(path).iloc[:3, 0]",
        "pd.read_csv(path).iloc[:9:3]",
        "pd.read_csv(path).loc[:3]",
        "pd.read_excel(path).head()",
        "df.head()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn reassign_ladder() {
    let rule = "reassign-ladder";
    for (before, after) in [
        (
            r#"df = df.dropna(subset=["price"])
df = df.rename(columns={"qty": "units"})
df = df.assign(total=pd.col("price") * pd.col("units"))"#,
            r#"df = (
    df.dropna(subset=["price"])
    .rename(columns={"qty": "units"})
    .assign(total=pd.col("price") * pd.col("units"))
)"#,
        ),
        (
            r#"def f(df):
    df = df.fillna(df.mean())  # gaps
    # Names.
    df = df.rename(
        columns={

            "a": """b
c""",
        },
    )

    df = df.head()  # few
    return df"#,
            r#"def f(df):
    df = (
        df.fillna(df.mean())  # gaps
        # Names.
        .rename(
            columns={

                "a": """b
c""",
            },
        )

        .head()
    )  # few
    return df"#,
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "df is assigned three or more times in a row",
        );
    }
    let cells = "df = df.dropna()\n# %%\ndf = df.head()\ndf = df.round()\n# a note\ndf = df.tail()";
    let diagnostics = check(rule, &format!("{IMPORTS}{cells}\n"));
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].location.line.get(), 8);
    assert!(
        diagnostics[0]
            .message
            .contains("as in df = df.head(...).round(...).tail(...), in parentheses")
    );
    for line in [
        // A later step reads the frame of the step before it.
        "df = df.dropna()\ndf = df.assign(x=df[\"a\"])\ndf = df.head()",
        "df = df.dropna(); df = df.round(); df = df.head()",
        "df = df.dropna()\ndf = (df.round())\ndf = df.head()",
        "s = s.replace(\"a\", \"b\")\ns = s.replace(\"c\", \"d\")\ns = s.dropna()",
    ] {
        let diagnostics = check(rule, &format!("{IMPORTS}{line}\n"));
        assert_eq!(diagnostics.len(), 1, "{line}");
        assert_eq!(
            diagnostics[0].fix.is_none(),
            !line.starts_with("s ="),
            "{line}"
        );
    }
    for line in [
        "df = df.dropna()\ndf = df.head()",
        "df = df.dropna()\ndf = df.head()\nprint(df)\ndf = df.round()",
        "df = df.dropna()\n# %%\ndf = df.head()\n# In[2]:\ndf = df.round()",
        "df = df.dropna()\ndf = other.head()\ndf = df.round()",
        "name = name.strip()\nname = name.lower()\nname = name.title()",
        "s = s.replace(\"a\", \"b\")\ns = s.replace(\"c\", \"d\")\ns = s.replace(\"e\", \"\")",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn reduction_level_argument() {
    let rule = "reduction-level-argument";
    for (before, after) in [
        (
            r#"totals = df["load"].sum(level="region")"#,
            r#"totals = df["load"].groupby(level="region").sum()"#,
        ),
        (
            "(a - b).kurt(level=[0, 1])",
            "(a - b).groupby(level=[0, 1]).kurt()",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            &format!(
                "raises TypeError on pandas 3. Write {}.",
                after.trim_start_matches("totals = ")
            ),
        );
    }
    for line in [
        r#"df.max(axis=0, level="k")"#,
        "df.sum(level=None)",
        "df.sum(level=0, **options)",
        "df.sum(\n    # region\n    level=0\n)",
    ] {
        assert_manual(rule, line);
    }
    let source = format!("{IMPORTS}df.max(axis=0, level=\"k\")\n");
    assert!(
        check(rule, &source)[0]
            .message
            .ends_with("Group by the level first, as in df.groupby(level=0).max().")
    );
    for line in [
        "df.sum()",
        "df.sum(axis=0)",
        "df.groupby(level=0).sum()",
        r#"df.sort_index(level="k")"#,
        "total(level=0)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn reindex_to_date_range() {
    let rule = "reindex-to-date-range";
    for (before, after) in [
        (
            r#"full = ts.reindex(pd.date_range(ts.index.min(), ts.index.max(), freq="15min"))"#,
            r#"full = ts.asfreq("15min")"#,
        ),
        (
            r#"df["a"].reindex(pd.date_range(df["a"].index.min(), df["a"].index.max(), freq=step))"#,
            r#"df["a"].asfreq(step)"#,
        ),
    ] {
        assert_fix(rule, before, after, "asfreq fills in the missing steps");
    }
    assert_manual(
        rule,
        "ts.reindex(pd.date_range(ts.index.min(), ts.index.max(), freq=\"h\"  # hours\n))",
    );
    for line in [
        r#"ts.reindex(pd.date_range(other.index.min(), ts.index.max(), freq="h"))"#,
        r#"ts.reindex(pd.date_range(ts.index.max(), ts.index.min(), freq="h"))"#,
        "ts.reindex(pd.date_range(ts.index.min(), ts.index.max()))",
        r#"ts.reindex(pd.date_range(ts.index.min(), ts.index.max(), freq="h", tz="UTC"))"#,
        r#"ts.reindex(pd.date_range(ts.index.min(), ts.index.max(), freq="h"), fill_value=0)"#,
        r#"ts.reindex(other.date_range(ts.index.min(), ts.index.max(), freq="h"))"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn rename_after_agg() {
    let rule = "rename-after-agg";
    for (before, after) in [
        (
            r#"summary = df.groupby("region").agg({"load": "mean"}).rename(columns={"load": "mean_load"})"#,
            r#"summary = df.groupby("region").agg(mean_load=("load", "mean"))"#,
        ),
        (
            r#"g.aggregate({"b": "mean", "w": "sum"}).rename(columns={"b": "b_mean", "w": "w_total"}).head()"#,
            r#"g.aggregate(b_mean=("b", "mean"), w_total=("w", "sum")).head()"#,
        ),
    ] {
        assert_fix(rule, before, after, "Name the result columns in agg itself");
    }
    for line in [
        r#"g.agg({"b": "mean"}).rename(columns={"b": "class"})"#,
        r#"g.agg({"b": "mean"}).rename(columns={"b": "b mean"})"#,
        r#"g.agg({"b": "mean"}).rename(columns={"b": "func"})"#,
        r#"g.agg({"b": "mean"}).rename(columns={"c": "d"})"#,
        r#"g.agg({"b": np.mean}).rename(columns={"b": "x"})"#,
        r#"g.agg({"b": "mean"}).rename(columns=names)"#,
        r#"g.agg({"b": "mean"}).rename(columns={"b": "x"}, index=str)"#,
        r#"g.agg({"b": "mean", "c": "sum"}).rename(columns={"b": "x", "c": "x"})"#,
        r#"g.agg({"b": "mean", "c": "sum"}).rename(columns={"b": "x"})"#,
        r#"g.agg({"b": "mean", "c": "sum", "d": "min"}).rename(columns={"b": "x", "c": "y", "d": "z"})"#,
        r#"(g.agg({"b": "mean"})).rename(columns={"b": "x"})"#,
        "g.agg({\"b\": \"mean\"}).rename(  # name\n    columns={\"b\": \"x\"})",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"g.agg({"b": "mean"}).rename(index=str.upper)"#,
        r#"g.agg({"b": ["mean", "sum"]}).rename(columns={"b": "x"})"#,
        r#"g.agg(functions).rename(columns={"b": "x"})"#,
        r#"g.agg("mean").rename(columns={"b": "x"})"#,
        r#"df.rename(columns={"b": "x"})"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn repeat_rows_by_index() {
    let rule = "repeat-rows-by-index";
    let message = "This repeats every row of keys through its index.";
    for (before, after) in [
        (
            r#"long = keys.loc[keys.index.repeat(POSITIONS)].reset_index(drop=True)
long["position"] = np.tile(np.arange(POSITIONS), len(keys))"#,
            r#"positions = pd.DataFrame({"position": np.arange(POSITIONS)})
long = keys.merge(positions, how="cross")"#,
        ),
        (
            r#"def f(keys, n):
    long = keys.loc[keys.index.repeat(n)].reset_index(drop=True)
    long["step"] = np.tile(np.arange(n), len(keys))  # tiled
    return long"#,
            r#"def f(keys, n):
    positions = pd.DataFrame({"step": np.arange(n)})
    long = keys.merge(positions, how="cross")  # tiled
    return long"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    let repeat = "long = keys.loc[keys.index.repeat(n)].reset_index(drop=True)";
    for line in [
        "keys.loc[keys.index.repeat(n)]".to_string(),
        "keys.iloc[np.repeat(np.arange(len(keys)), n)]".to_string(),
        "keys.loc[np.repeat(keys.index, n)]".to_string(),
        repeat.to_string(),
        format!("{repeat}\nlong[\"p\"] = np.tile(np.arange(m), len(keys))"),
        format!("{repeat}\nlong[\"p\"] = np.repeat(np.arange(n), len(keys))"),
        format!("{repeat}\nother[\"p\"] = np.tile(np.arange(n), len(keys))"),
        format!("positions = 1\n{repeat}\nlong[\"p\"] = np.tile(np.arange(n), len(keys))"),
        format!("{repeat}  # all\nlong[\"p\"] = np.tile(np.arange(n), len(keys))"),
        "keys = keys.loc[keys.index.repeat(n)].reset_index(drop=True)\nkeys[\"p\"] = np.tile(np.arange(n), len(keys))".to_string(),
        "long = keys.loc[keys.index.repeat(n)].reset_index()\nlong[\"p\"] = np.tile(np.arange(n), len(keys))".to_string(),
    ] {
        assert_manual(rule, &line);
    }
    for line in [
        "keys.loc[other.index.repeat(n)]",
        "keys.iloc[keys.index.repeat(n)]",
        "keys.loc[np.arange(n)]",
        "keys[np.repeat(a, n)]",
        "keys.index.repeat(n)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn repeated_reset_index() {
    let rule = "repeated-reset-index";
    let message = "This function calls reset_index three times or more.";
    for (before, after) in [
        (
            r"def summary(rows):
    group = rows.groupby(KEY, sort=False)
    keys = group.size().reset_index()[KEY]
    labels = group[LABELS].first().reset_index(drop=True)
    return keys.join(labels).reset_index(drop=True)",
            r"def summary(rows):
    return rows.groupby(KEY, sort=False, as_index=False)[LABELS].first()",
        ),
        (
            r#"@cached
def summary(rows):  # one row per shop
    """Return totals."""
    g = rows.groupby("shop",)
    k = g.size().reset_index()[["shop"]]
    t = g[["sold"]].sum().reset_index(drop=True)
    return k.join(t).reset_index(drop=True)"#,
            r#"@cached
def summary(rows):  # one row per shop
    """Return totals."""
    return rows.groupby("shop", as_index=False)[["sold"]].sum()"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "def f(a):\n    if a:\n        a = a.reset_index()\n    b = a.reset_index()\n    return b.reset_index()",
        "async def f(a):\n    return a.reset_index().reset_index(), a.reset_index()",
        "def f(a):\n    b = a.reset_index()\n    return a.reset_index(), b.reset_index()",
        "def f(a):\n    def g(b):\n        return b.reset_index()\n    return g(a.reset_index()).reset_index()",
        // Only the inner function is reported.
        "def f(a):\n    def g(b):\n        return b.reset_index().reset_index().reset_index()\n    return g(a).reset_index()",
        // Another key, or a comment in the body.
        "def f(rows):\n    g = rows.groupby(\"a\")\n    k = g.size().reset_index()[[\"b\"]]\n    t = g[[\"c\"]].sum().reset_index(drop=True)\n    return k.join(t).reset_index(drop=True)",
        "def f(rows):\n    g = rows.groupby(\"a\")\n    k = g.size().reset_index()[[\"a\"]]  # keys\n    t = g[[\"c\"]].sum().reset_index(drop=True)\n    return k.join(t).reset_index(drop=True)",
    ] {
        assert_manual(rule, line);
    }
    let decorated = format!(
        "{IMPORTS}@cached\ndef f(a):\n    return a.reset_index().reset_index().reset_index()\n"
    );
    assert_eq!(check(rule, &decorated)[0].location.line.get(), 7);
    for line in [
        "def f(a):\n    return a.reset_index().reset_index()",
        "def f(a):\n    if a:\n        return a.reset_index(), a.reset_index(), a.reset_index()\n    return ()",
        "a.reset_index().reset_index().reset_index()",
        "def f(a):\n    # .reset_index( .reset_index( .reset_index(\n    return a",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn replace_with_mapping() {
    let rule = "replace-with-mapping";
    for (before, after) in [
        (
            "mapping = {\"a\": \"b\"}\nnames = df[\"name\"].replace(mapping)",
            "mapping = {\"a\": \"b\"}\nnames = df[\"name\"].map(lambda v: mapping.get(v, v))",
        ),
        (
            "def f(s, v: dict[str, str]):\n    return s.replace(v)",
            "def f(s, v: dict[str, str]):\n    return s.map(lambda value: v.get(value, value))",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "replace takes longer with every key in the mapping. Write ",
        );
    }
    assert_manual(rule, "m = {}\ns.replace(  # names\n    m)");
    for line in [
        "s.replace(mapping)",
        "def f(s, names):\n    return s.replace(names)",
        "from pathlib import Path\ntarget = Path(\"b\")\nsource.replace(target)",
        "m = {}\nm = load()\ns.replace(m)",
        "m = {}\ns.str.replace(m)",
        "m = {}\ns.replace(m, regex=True)",
        r#"s.replace({"a": "b"})"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn rolling_apply() {
    let rule = "rolling-apply";
    for (name, is_safe) in [
        ("min", true),
        ("max", true),
        ("median", true),
        ("sum", false),
        ("mean", false),
        ("std", false),
        ("var", false),
    ] {
        for window in ["rolling(20, min_periods=1)", "expanding()"] {
            let before = format!("s = df[\"load\"].{window}.apply(lambda w: w.{name}())");
            let source = format!("{IMPORTS}{before}\n");
            let diagnostics = check(rule, &source);
            assert_eq!(diagnostics.len(), 1, "{before}");
            assert!(
                diagnostics[0]
                    .message
                    .starts_with(&format!("Call df[\"load\"].{window}.{name}() directly."))
            );
            let applied = apply_fixes(&source, &diagnostics, false).1;
            assert_eq!(applied == 1, is_safe, "{before}");
            let fixed = apply_fixes(&source, &diagnostics, true).0;
            assert_eq!(
                fixed,
                format!("{IMPORTS}s = df[\"load\"].{window}.{name}()\n")
            );
        }
    }
    for (before, after) in [
        ("s.rolling(20).agg(np.max)", "s.rolling(20).max()"),
        ("s.rolling(20).aggregate(np.sum)", "s.rolling(20).sum()"),
        (
            "x = (\n    s.rolling(20)\n    .apply(np.mean, raw=True)\n)",
            "x = (\n    s.rolling(20)\n    .mean()\n)",
        ),
    ] {
        assert_fix(rule, before, after, "A NumPy function passed to a rolling");
    }
    for (line, message) in [
        ("s.rolling(20).agg(np.std)", "Call the window method"),
        (
            "s.rolling(20).apply(np.var, raw=True)",
            "Call the window method",
        ),
        ("s.rolling(20).apply(spread)", "Without raw=True"),
        ("s.expanding().apply(np.mean)", "Without raw=True"),
        (
            "s.rolling(20).apply(lambda w: w.max() - w.min())",
            "Without raw=True",
        ),
        (
            "s.rolling(20).apply(lambda w: w.quantile(0.9))",
            "Without raw=True",
        ),
        (
            "s.rolling(20).apply(lambda w:  # peak\n    w.max())",
            "Call s.rolling(20).max()",
        ),
    ] {
        assert_manual(rule, line);
        let found = &check(rule, &format!("{IMPORTS}{line}\n"))[0].message;
        assert!(found.contains(message), "{line}: {found}");
    }
    for line in [
        "s.rolling(20).apply(spread, raw=True)",
        "s.rolling(20).apply(spread, raw=False)",
        "s.rolling(20).apply(spread, engine=\"numba\")",
        "s.rolling(20).apply(spread, True)",
        "s.rolling(20).apply(spread, **options)",
        "s.rolling(20).apply(lambda w: w.count())",
        "s.rolling(20).agg(\"max\")",
        "s.rolling(20).agg(np.ptp)",
        "s.expanding().agg(np.max)",
        "s.apply(spread)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn row_loop() {
    let rule = "row-loop";
    let rows = "runs Python once per row. Compute on whole columns instead";
    for (before, after, message) in [
        (
            "total = sum(row.load * row.weight for row in df.itertuples())",
            "total = (df[\"load\"] * df[\"weight\"]).sum()",
            rows,
        ),
        (
            "names = [r[\"k\"] for r in df.to_dict(orient=\"records\")]",
            "names = df[\"k\"].tolist()",
            rows,
        ),
        (
            "x = [row[\"a\"] * 2 for _, row in df.iterrows()]",
            "x = (df[\"a\"] * 2).tolist()",
            "iterrows() builds a Series for every row.",
        ),
        (
            "for _, row in df.iterrows():\n    total += row[\"a\"] * row[\"w\"]",
            "total += (df[\"a\"] * df[\"w\"]).sum()",
            "iterrows() builds a Series for every row.",
        ),
        (
            "for i in range(len(df)):\n    total += df.iloc[i][\"a\"] - df[\"b\"].iloc[i]",
            "total += (df[\"a\"] - df[\"b\"]).sum()",
            "A loop over row numbers runs Python once per row.",
        ),
        (
            "out = []\nfor row in df.itertuples(index=False):\n    out.append(row.a)",
            "out = df[\"a\"].tolist()",
            rows,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        "for _, row in df.iterrows():\n    send(row)",
        "x = [Order(row) for _, row in df.iterrows()]",
        "for row in df.itertuples():\n    print(row.a)",
        "for row in df.itertuples():\n    total += row.a\nprint(row)",
        "for row in df.itertuples():\n    total += row.Index",
        "for row in df.itertuples():\n    total += row.a * scale",
        "for a, b in df.itertuples(index=False):\n    total += a * b",
        "x = {row.k: row.a for row in df.itertuples()}",
        "sum({row.a for row in df.itertuples()})",
        "x = [row.a for row in df.itertuples() if row.b]",
        "x = [row.a for row in load().itertuples()]",
        "for i in range(len(df)):\n    df.loc[i, \"a\"] = 1",
        "for i in range(len(df)):\n    total += df[\"a\"][i + 1]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "for row in df.itertuples():\n    send(row.a)",
        "for a, b in df.itertuples(index=False):\n    send(a, b)",
        "for row in df.itertuples():\n    rows.append((row.a, row.b))",
        "x = [Order(id=row[\"id\"]) for row in df.to_dict(\"records\")]",
        "x = [divmod(row[\"a\"], 3) for row in df.to_dict(\"records\")]",
        "x = [{\"a\": row.a} for row in df.itertuples()]",
        "x = [(row.a, row.b) for row in df.itertuples()]",
        "x = [str(row.a) for row in df.itertuples()]",
        "x = [parse(row.a) + 1 for row in df.itertuples()]",
        "x = {row.k: parse(row.a) for row in df.itertuples()}",
        "for row in df.to_dict():\n    print(row)",
        "rows = list(df.itertuples())",
        "for i in range(len(items)):\n    total += items[i]",
        "for i in range(len(rows)):\n    for j in range(3):\n        total += rows[i][j]",
        "for i in range(len(df)):\n    total += other.iloc[i][\"a\"]",
    ] {
        assert_clean(rule, line);
    }
    let rules = RuleSet::from_selectors(&["pandas/row-loop".to_string()], &[]).unwrap();
    let source = format!("{IMPORTS}for _, row in df.iterrows():\n    print(row)\n");
    let result = xpx::check_source(&source, Path::new("tests/test_rows.py"), &rules);
    assert!(result.diagnostics.is_empty());
}

#[test]
fn row_window_on_uneven_times() {
    let rule = "row-window-on-uneven-times";
    for line in [
        r#"weekly = df.rolling(7, on="day")["sold"].sum()"#,
        r#"df.rolling(window=3, on="day", min_periods=1).sum()"#,
        r#"df.rolling(on="day", window=3).sum()"#,
        r#"df.groupby("k").rolling(3, on="day").sum()"#,
    ] {
        assert_manual(rule, line);
        let message = &check(rule, &format!("{IMPORTS}{line}\n"))[0].message;
        assert!(message.starts_with("on=\"day\" names the time column"));
        assert!(message.ends_with("as in rolling(\"7D\", on=\"day\")."));
    }
    for line in [
        r#"df.rolling("7D", on="day")["sold"].sum()"#,
        r#"df.rolling(width, on="day")["sold"].sum()"#,
        "df.rolling(7).sum()",
        "df.rolling(7, on=None).sum()",
        r#"rolling(7, on="day")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn set_index_then_resample() {
    let rule = "set-index-then-resample";
    for (before, after, message) in [
        (
            r#"daily = df.set_index("time").resample("D")["load"].sum()"#,
            r#"daily = df.resample("D", on="time")["load"].sum()"#,
            r#"Write df.resample("D", on="time")."#,
        ),
        (
            "x = (\n    df[[\"a\", \"d\"]]\n    .set_index(\"d\")\n    .resample(\"W\", closed=\"left\")\n    .mean()\n)",
            "x = (\n    df[[\"a\", \"d\"]]\n    .resample(\"W\", closed=\"left\", on=\"d\")\n    .mean()\n)",
            r#".resample("W", closed="left", on="d")."#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df.set_index("d").resample("D", **options).sum()"#,
        "x = (\n    df.set_index(\n        \"d\"  # day\n    ).resample(\"D\").sum()\n)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.set_index("d").resample("D").asfreq()"#,
        r#"df.set_index("d").resample("D").agg(f)"#,
        r#"df.set_index("d").resample("D")["b"].ffill()"#,
        r#"df.set_index("d").resample("D")"#,
        r#"df.set_index("d").resample("D", level="d").sum()"#,
        r#"df.set_index(["d", "k"]).resample("D").sum()"#,
        r#"df.set_index("d", drop=False).resample("D").sum()"#,
        r#"df.set_index("d").sort_index().resample("D").sum()"#,
        r#"df.resample("D", on="d").sum()"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn silent_dtype_coercion() {
    let rule = "silent-dtype-coercion";
    for line in [
        "amount = pd.to_numeric(raw_amount, errors='coerce')",
        "amount = raw.astype(\"int64\", errors=\"ignore\")",
        "amount = pd.to_numeric(raw).astype(int)",
        "amount = pd.to_numeric(raw).astype(\"uint8\")",
        "amount = pd.to_numeric(raw).astype(np.int32)",
        "s = pd.to_numeric(raw)\nprint(s)\ncounts = s.astype(\"int32\")",
        "df[\"a\"] = pd.to_numeric(df[\"a\"])\ndf[\"a\"] = df[\"a\"].astype(int)",
        "from pandas import to_numeric\namount = to_numeric(raw, errors=\"coerce\")",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "amount = pd.to_numeric(raw_amount, errors='raise')",
        "amount = pd.to_numeric(raw_amount, errors=errors)",
        "when = pd.to_datetime(raw, errors=\"coerce\")",
        "when = pd.to_datetime(raw, errors=\"ignore\")",
        "amount = pd.to_numeric(raw).astype(\"Int64\")",
        "amount = pd.to_numeric(raw).astype(float)",
        "amount = raw.astype(int)",
        "counts = s.astype(int)\ns = pd.to_numeric(raw)",
        "s = pd.to_numeric(raw)\ndef f():\n    return s.astype(int)",
        "amount = parser.to_numeric(raw, errors=\"coerce\")",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn sort_then_head() {
    let rule = "sort-then-head";
    for (before, after, message) in [
        (
            r#"smallest = df.sort_values("load").head(10)"#,
            r#"smallest = df.nsmallest(10, "load")"#,
            r#"nsmallest finds the rows without sorting the whole frame. Write df.nsmallest(10, "load")."#,
        ),
        (
            r#"largest = df.sort_values("load", ascending=False).head(10)"#,
            r#"largest = df.nlargest(10, "load")"#,
            r#"Write df.nlargest(10, "load")."#,
        ),
        (
            "x = (\n    df[df[\"a\"] > 1]\n    .sort_values(\"b\")\n    .head(n=5)\n)",
            "x = (\n    df[df[\"a\"] > 1]\n    .nsmallest(5, \"b\")\n)",
            "nsmallest finds the rows",
        ),
        (
            r#"df["a"].sort_values().head(3)"#,
            r#"df["a"].nsmallest(3)"#,
            r#"nsmallest finds the values without sorting the whole column. Write df["a"].nsmallest(3)."#,
        ),
        (
            r#"self.df.sort_values("w").iloc[0]"#,
            r#"self.df.iloc[self.df["w"].argmin()]"#,
            r#"argmin finds the row without sorting the whole frame. Write self.df.iloc[self.df["w"].argmin()]."#,
        ),
        (
            r#"df.sort_values("w", ascending=False).iloc[0]"#,
            r#"df.iloc[df["w"].argmax()]"#,
            "argmax finds the row",
        ),
        (
            r#"df["a"].sort_values().iloc[0]"#,
            r#"df["a"].min()"#,
            r#"read one value. Call df["a"].min()."#,
        ),
        (
            r#"df["a"].sort_values().values[0]"#,
            r#"df["a"].min()"#,
            "read one value.",
        ),
        (
            r#"df["a"].sort_values(ascending=False).iloc[0]"#,
            r#"df["a"].max()"#,
            r#"Call df["a"].max()."#,
        ),
        (
            r#"df["a"].sort_values(ascending=False).values[0]"#,
            r#"df["a"].max()"#,
            "read one value.",
        ),
        (
            r#"df["a"].sort_values().iloc[-1]"#,
            r#"df["a"].max()"#,
            r#"its last value, which is NaN when a value is missing. Write df["a"].max()."#,
        ),
        (
            r#"df["a"].sort_values().index[0]"#,
            r#"df["a"].idxmin()"#,
            r#"read one label. Call df["a"].idxmin()."#,
        ),
        (
            r#"df.sort_values("w").iloc[-1]"#,
            r#"df.iloc[df["w"].argmax()]"#,
            r#"read its last row. Write df.iloc[df["w"].argmax()]."#,
        ),
        (
            r#"df.sort_values("w").tail(5)"#,
            r#"df.nlargest(5, "w")"#,
            r#"Write df.nlargest(5, "w"), which lists them largest first."#,
        ),
        (
            r#"sorted(df["a"])[0]"#,
            r#"df["a"].min()"#,
            r#"Write df["a"].min()."#,
        ),
        (
            r#"sorted(df["a"])[-1]"#,
            r#"df["a"].max()"#,
            r#"Write df["a"].max()."#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df.sort_values(["k", "b"]).tail(5)"#,
        r#"df.sort_values(["k", "b"]).iloc[-1]"#,
        r#"df.sort_values(by="b").tail(5)"#,
        r#"df.sort_values("b").tail(-5)"#,
        r#"df[df["a"] > 1].sort_values("b").tail(5)"#,
        r#"load().sort_values("b").iloc[-1]"#,
        r#"load().frame.sort_values("b").iloc[0]"#,
        r#"(df.sort_values("b")).head(5)"#,
        "df.sort_values(\"b\").head(  # few\n    5)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.sort_values("b").head(-3)"#,
        r#"df.sort_values("b").head()"#,
        r#"df.sort_values(["k", "b"]).head(5)"#,
        r#"df.sort_values("b", ignore_index=True).head(5)"#,
        r#"df["b"].sort_values(ascending=False).head(5)"#,
        r#"df["b"].sort_values(ascending=False).iloc[-1]"#,
        r#"df.sort_values("b", ascending=False).tail(5)"#,
        r#"df.sort_values("b").iloc[5]"#,
        r#"df[df["a"] > 1].sort_values("b").iloc[0]"#,
        r#"df["b"].sort_values().values[-1]"#,
        "sorted(values)[0]",
        r#"sorted(df["a"], key=str)[0]"#,
        r#"sorted(df["a"])[1]"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn stack_dropna() {
    let rule = "stack-dropna";
    for (before, after) in [
        ("wide.stack(future_stack=False)", "wide.stack()"),
        ("wide.stack(0, future_stack=False)", "wide.stack(0)"),
        (
            "wide.stack(future_stack=False, level=\"k\")",
            "wide.stack(level=\"k\")",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "future_stack=False selects the old stack",
        );
    }
    for line in [
        "long = wide.stack(dropna=True)",
        "long = wide.stack(dropna=False)",
        "long = wide.stack(\n    future_stack=False  # old\n    , level=0)",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "wide.stack()",
        "wide.stack().dropna(how=\"all\")",
        "wide.stack(future_stack=True)",
        "wide.unstack(dropna=True)",
        "np.stack([a, b])",
    ] {
        assert_clean(rule, line);
    }
    // The two arguments have their own severity.
    let source = format!("{IMPORTS}wide.stack(dropna=True, future_stack=False)\n");
    let severities: Vec<Severity> = check(rule, &source)
        .iter()
        .map(|diagnostic| diagnostic.severity)
        .collect();
    assert_eq!(severities, [Severity::Error, Severity::Warning]);
}

#[test]
fn stack_then_reset_index() {
    let rule = "stack-then-reset-index";
    for (line, melt) in [
        (
            r#"long = df.set_index("id").stack().reset_index()"#,
            r#"as in df.melt(id_vars="id", var_name="year", value_name="sales"),"#,
        ),
        (
            r#"df[cols].set_index(keys=["a", "b"]).stack(future_stack=True).reset_index(name="v")"#,
            r#"as in df[cols].melt(id_vars=["a", "b"], var_name="year", value_name="sales"),"#,
        ),
    ] {
        assert_manual(rule, line);
        let message = &check(rule, &format!("{IMPORTS}{line}\n"))[0].message;
        assert!(message.contains(melt), "{message}");
    }
    for line in [
        r#"df.set_index("id").stack()"#,
        r#"df.set_index("id")[years].stack().reset_index()"#,
        r#"df.set_index("id", drop=False).stack().reset_index()"#,
        r#"df.set_index("id").unstack().reset_index()"#,
        "df.stack().reset_index()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn str_replace_regex_default() {
    let rule = "str-replace-regex-default";
    for (before, after) in [
        (
            r#"digits = df["phone"].str.replace(r"\D", "")"#,
            r#"digits = df["phone"].str.replace(r"\D", "", regex=True)"#,
        ),
        (
            r#"s.str.replace("[^a-y]", "", n=1)"#,
            r#"s.str.replace("[^a-y]", "", n=1, regex=True)"#,
        ),
        (
            r#"s.str.replace("^x", "X",)"#,
            r#"s.str.replace("^x", "X", regex=True,)"#,
        ),
        (
            r#"s.str.replace("x|y", "_")"#,
            r#"s.str.replace("x|y", "_", regex=True)"#,
        ),
        (
            r#"s.str.replace(".*z", "")"#,
            r#"s.str.replace(".*z", "", regex=True)"#,
        ),
        (
            r#"s.str.replace("(ab)+", "")"#,
            r#"s.str.replace("(ab)+", "", regex=True)"#,
        ),
        (
            r#"s.str.replace(rf"{names[0]}\s", "")"#,
            r#"s.str.replace(rf"{names[0]}\s", "", regex=True)"#,
        ),
    ] {
        assert_fix(rule, before, after, "Pass regex=True.");
    }
    assert_manual(rule, r#"s.str.replace(r"\d", "", **options)"#);
    for line in [
        r#"s.str.replace(r"\d+", "", regex=True)"#,
        r#"s.str.replace(r"\d+", "", regex=False)"#,
        r#"s.str.replace(r"\d+", "", -1, None, 0, True)"#,
        r#"s.str.replace(".", "")"#,
        r#"s.str.replace("$", "")"#,
        r#"s.str.replace("(", "")"#,
        r#"s.str.replace("[]", "")"#,
        r#"s.str.replace("^", "")"#,
        r#"s.str.replace(" | ", "")"#,
        r#"s.str.replace(f"{names[0]}", "")"#,
        "s.str.replace(pattern, \"\")",
        r#""[x]".replace("[x]", "")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn strftime_date_part() {
    let rule = "strftime-date-part";
    let number = "parses the text back into a number.";
    for (before, after, message) in [
        (
            r#"year = df["time"].dt.strftime("%Y").astype(int)"#,
            r#"year = df["time"].dt.year"#,
            r#"Read the part with df["time"].dt.year."#,
        ),
        (
            r#"s.dt.strftime("%m").astype("int64")"#,
            "s.dt.month",
            number,
        ),
        (
            r#"s.dt.strftime("%H").astype(np.int32)"#,
            "s.dt.hour",
            number,
        ),
        (
            "x = (\n    s.dt\n    .strftime(\"%j\")\n    .astype(\"int\")\n)",
            "x = (\n    s.dt\n    .dayofyear\n)",
            number,
        ),
        (
            r#"weekday = df["time"].dt.strftime("%A")"#,
            r#"weekday = df["time"].dt.day_name()"#,
            r#"strftime("%A") formats one date at a time in Python. Call df["time"].dt.day_name()."#,
        ),
        (
            r#"s.dt.strftime("%B").str.lower()"#,
            "s.dt.month_name().str.lower()",
            "Call s.dt.month_name().",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(rule, "s.dt.strftime(\"%Y\").astype(  # number\n    int)");
    assert_manual(rule, r#"(s.dt.strftime("%Y")).astype(int)"#);
    for line in [
        r#"s.dt.strftime("%Y")"#,
        r#"s.dt.strftime("%Y").astype(str)"#,
        r#"s.dt.strftime("%Y").astype("int8")"#,
        r#"s.dt.strftime("%Y%m").astype(int)"#,
        r#"s.dt.strftime("%d").astype(int)"#,
        r#"stamp.strftime("%A")"#,
        "s.dt.strftime(style)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn strftime_round_trip() {
    let rule = "strftime-round-trip";
    for (before, after, message) in [
        (
            r#"day = pd.to_datetime(df["time"].dt.strftime("%Y-%m-%d"))"#,
            r#"day = df["time"].dt.normalize()"#,
            r#"to drop the time. Call df["time"].dt.normalize()."#,
        ),
        (
            "day = pd.to_datetime(\n    df[\"time\"]\n    .dt.strftime(\"%Y-%m-%d\")\n)",
            "day = (df[\"time\"]\n    .dt.normalize())",
            "to drop the time.",
        ),
        (
            r#"pd.to_datetime(s.dt.strftime("%Y-%m-%d %H"))"#,
            r#"s.dt.floor("h")"#,
            r#"to drop the minutes. Call s.dt.floor("h")."#,
        ),
        (
            r#"pd.to_datetime(s.dt.strftime("%Y-%m-%d %H:00:00"))"#,
            r#"s.dt.floor("h")"#,
            "to drop the minutes.",
        ),
        (
            r#"df[df["d"].dt.strftime("%Y-%m-%d") == "2022-06-01"]"#,
            r#"df[df["d"].dt.normalize() == pd.Timestamp("2022-06-01")]"#,
            r#"Write df["d"].dt.normalize() == pd.Timestamp("2022-06-01")."#,
        ),
        (
            r#"s.dt.strftime("%Y-%m-%d") != day"#,
            "s.dt.normalize() != pd.Timestamp(day)",
            "Write s.dt.normalize() != pd.Timestamp(day).",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    assert_manual(
        rule,
        "pd.to_datetime(  # day\n    s.dt.strftime(\"%Y-%m-%d\"))",
    );
    assert_manual(
        rule,
        r#"a.dt.strftime("%Y-%m-%d") == b.dt.strftime("%Y-%m-%d")"#,
    );
    for line in [
        r#"pd.to_datetime(s.dt.strftime("%Y-%m"))"#,
        r#"pd.to_datetime(s.dt.strftime("%Y-%m-%d"), utc=True)"#,
        r#"parser.parse(s.dt.strftime("%Y-%m-%d"))"#,
        r#"s.dt.strftime("%Y-%m-%d") > "2022-06-01""#,
        r#"s.dt.strftime("%Y-%m") == "2022-06""#,
        r#"stamp.strftime("%Y-%m-%d") == "2022-06-01""#,
    ] {
        assert_clean(rule, line);
    }
    let source = "from pandas import DataFrame\nx = s.dt.strftime(\"%Y-%m-%d\") == day\n";
    let (fixed, _) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(
        fixed,
        "from pandas import DataFrame\nimport pandas as pd\nx = s.dt.normalize() == \
         pd.Timestamp(day)\n"
    );
}

#[test]
fn subtract_shift() {
    let rule = "subtract-shift";
    for (before, after) in [
        (
            r#"change = df["load"] - df["load"].shift()"#,
            r#"change = df["load"].diff()"#,
        ),
        ("(s - s.shift(1)).abs()", "(s.diff()).abs()"),
        ("s - s.shift(periods=1)", "s.diff()"),
        ("(a + b) - (a + b).shift()", "(a + b).diff()"),
        (
            r#"x = 2 * (df['a'] - df["a"].shift())"#,
            r#"x = 2 * (df["a"].diff())"#,
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "diff() is the difference from the previous row. Write ",
        );
    }
    assert_manual(rule, "x = (s  # now\n    - s.shift())");
    for line in [
        "s - s.shift(2)",
        "s - s.shift(-1)",
        "s - s.shift(1, fill_value=0)",
        "s - s.shift(freq=\"D\")",
        "s - t.shift()",
        "s.shift() - s",
        "s + s.shift()",
        "(s > 5) - (s > 5).shift()",
        "(not s) - (not s).shift()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn text_time_key() {
    let rule = "text-time-key";
    for (format, rounded) in [
        ("%Y", "to_period(\"Y\")"),
        ("%Y-%m", "to_period(\"M\")"),
        ("%Y-%m-%d", "floor(\"D\")"),
        ("%Y-%m-%d %H", "floor(\"h\")"),
        ("%Y-%m-%d %H:00", "floor(\"h\")"),
        ("%Y-%m-%d %H:%M", "floor(\"min\")"),
    ] {
        assert_fix(
            rule,
            &format!("df.groupby(df[\"time\"].dt.strftime(\"{format}\"))[\"load\"].sum()"),
            &format!("df.groupby(df[\"time\"].dt.{rounded})[\"load\"].sum()"),
            "Grouping on formatted text is slow.",
        );
    }
    assert_fix(
        rule,
        r#"df.groupby(by=["k", s.dt.strftime("%Y-%m").rename("month")]).size()"#,
        r#"df.groupby(by=["k", s.dt.to_period("M").rename("month")]).size()"#,
        "Grouping on formatted text is slow.",
    );
    for line in [
        r#"df.groupby(s.dt.strftime("%A")).size()"#,
        "df.groupby(s.dt.strftime(style)).size()",
        "df.groupby(s.dt.strftime(  # month\n    \"%Y-%m\")).size()",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"s.dt.strftime("%Y-%m")"#,
        r#"df.assign(m=s.dt.strftime("%Y-%m")).groupby("m").size()"#,
        r#"df.groupby("k").apply(s.dt.strftime("%Y-%m"))"#,
        r#"df.groupby(stamp.strftime("%Y-%m")).size()"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn timedelta_per_value() {
    let rule = "timedelta-per-value";
    for (keyword, unit) in [
        ("weeks", "W"),
        ("days", "D"),
        ("hours", "h"),
        ("minutes", "min"),
        ("seconds", "s"),
        ("milliseconds", "ms"),
        ("microseconds", "us"),
    ] {
        for (class, method) in [
            ("pd.Timedelta", "apply"),
            ("pd.DateOffset", "map"),
            ("timedelta", "apply"),
        ] {
            let after = format!("pd.to_timedelta(df[\"n\"], unit=\"{unit}\")");
            assert_fix(
                rule,
                &format!("df[\"n\"].{method}(lambda v: {class}({keyword}=v))"),
                &after,
                &format!("This builds one {class} per value. Write {after} on the whole column."),
            );
        }
    }
    for (before, after, message) in [
        (
            r#"s.map(lambda v: pd.Timedelta(v, unit="D"))"#,
            r#"pd.to_timedelta(s, unit="D")"#,
            "This builds one Timedelta per value.",
        ),
        (
            "s.apply(lambda v: pd.Timedelta(v, 'h'))",
            "pd.to_timedelta(s, unit='h')",
            "Write pd.to_timedelta(s, unit='h') on the whole column.",
        ),
        (
            r#"pd.to_timedelta(df["n"].astype(str) + " days")"#,
            r#"pd.to_timedelta(df["n"], unit="D")"#,
            r#"parses it again. Write pd.to_timedelta(df["n"], unit="D")."#,
        ),
        (
            r#"pd.to_timedelta((a + b).astype("str") + "h")"#,
            r#"pd.to_timedelta((a + b), unit="h")"#,
            "This writes each number as text",
        ),
        (
            r#"pd.to_timedelta(s.astype(str) + " minute")"#,
            r#"pd.to_timedelta(s, unit="min")"#,
            "This writes each number as text",
        ),
        (
            r#"pd.to_timedelta(s.astype(str) + "seconds")"#,
            r#"pd.to_timedelta(s, unit="s")"#,
            "This writes each number as text",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"pd.to_timedelta(s.astype(str) + ":00:00")"#,
        r#"pd.to_timedelta(s.astype(str) + f" {unit}")"#,
        "s.apply(\n    # days\n    lambda v: pd.Timedelta(days=v))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "s.apply(lambda v: pd.DateOffset(months=v))",
        "s.apply(lambda v: timedelta(hours=int(v)))",
        "s.apply(lambda v: pd.Timedelta(days=v, hours=1))",
        "s.apply(lambda v: pd.Timedelta(v))",
        "s.apply(lambda v: pd.Timedelta(v, unit=unit))",
        "s.apply(lambda v: timedelta(v, \"D\"))",
        "pd.to_timedelta(s.astype(str))",
        "pd.to_timedelta(s.astype(str) + units)",
        "pd.to_timedelta(s.astype(int) + \" days\")",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn to_csv_append_header() {
    let rule = "to-csv-append-header";
    for (before, after) in [
        (
            "for part in parts:\n    part.to_csv(path, mode=\"a\", index=False)",
            "for part in parts:\n    part.to_csv(path, mode=\"a\", index=False, header=False)",
        ),
        (
            "df.to_csv(\n    path,\n    mode='a+',\n)",
            "df.to_csv(\n    path,\n    mode='a+', header=False,\n)",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "to_csv with mode=\"a\" writes the header again on every call",
        );
    }
    for line in [
        "df.to_csv(path, mode=\"a\", **options)",
        "df.to_csv(*arguments, mode=\"a\")",
        "df.to_csv(path,  # log\n    mode=\"a\")",
        "df.to_csv(path, \\\n    mode=\"a\")",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        "df.to_csv(path, mode=\"a\", header=not os.path.exists(path))",
        "df.to_csv(path, \",\", \"\", None, None, False, mode=\"a\")",
        "df.to_csv(path, mode=\"w\")",
        "df.to_csv(path, mode=mode)",
        "df.to_csv(path)",
        "df.to_json(path, mode=\"a\")",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn to_csv_index() {
    let rule = "to-csv-index";
    for (before, after) in [
        ("df.to_csv(path)", "df.to_csv(path, index=False)"),
        (
            "df.to_csv(path, sep=\";\",)",
            "df.to_csv(path, sep=\";\", index=False,)",
        ),
        (
            "df.to_csv(*arguments)",
            "df.to_csv(*arguments, index=False)",
        ),
        (
            "df.to_csv(\n    path,  # export\n)",
            "df.to_csv(\n    path, index=False,  # export\n)",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "Pass index=False, or index=True if the index holds data.",
        );
    }
    for line in [
        "df.to_csv()",
        "df.to_csv(path, index=False)",
        "df.to_csv(path, index=True)",
        "df.to_csv(path, \",\", \"\", None, None, True, False)",
        "df.to_csv(path, **options)",
        "df.to_parquet(path)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn to_datetime_then_localize() {
    let rule = "to-datetime-then-localize";
    for (before, after) in [
        (
            r#"when = pd.to_datetime(df["raw"]).dt.tz_localize("UTC")"#,
            r#"when = pd.to_datetime(df["raw"], utc=True)"#,
        ),
        (
            r#"pd.to_datetime(values, format="%Y-%m-%d").tz_localize("utc")"#,
            r#"pd.to_datetime(values, format="%Y-%m-%d", utc=True)"#,
        ),
        (
            "x = (\n    pd.to_datetime(s)\n    .dt.tz_localize(\"UTC\")\n    .max()\n)",
            "x = (\n    pd.to_datetime(s, utc=True)\n    .max()\n)",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "to_datetime takes utc=True, which also reads text that carries an offset",
        );
    }
    assert_manual(
        rule,
        r#"pd.to_datetime(s, **options).dt.tz_localize("UTC")"#,
    );
    assert_manual(rule, r#"(pd.to_datetime(s).dt).tz_localize("UTC")"#);
    for line in [
        r#"pd.to_datetime(s).dt.tz_localize("Europe/Copenhagen")"#,
        r#"pd.to_datetime(s, utc=False).dt.tz_localize("UTC")"#,
        r#"pd.to_datetime(s,).dt.tz_localize("UTC")"#,
        "pd.to_datetime(s).dt.tz_localize(None)",
        "pd.to_datetime(  # raw\n    s).dt.tz_localize(\"UTC\")",
        r#"df["d"].dt.tz_localize("UTC")"#,
        r#"parser.to_datetime(s).tz_localize("UTC")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn tuple_slice_on_levels() {
    let rule = "tuple-slice-on-levels";
    for (before, after, message) in [
        (
            r#"rows = df.loc[("a", slice(None), 1), :]"#,
            r#"rows = df.loc[pd.IndexSlice["a", :, 1], :]"#,
            r#"Write pd.IndexSlice["a", :, 1] in place of the tuple, which is the same object."#,
        ),
        (
            r#"df.loc[:, ("x", slice(None))] = 0"#,
            r#"df.loc[:, pd.IndexSlice["x", :]] = 0"#,
            r#"Write pd.IndexSlice["x", :]"#,
        ),
        (
            "df.loc[(slice(None),)]",
            "df.loc[pd.IndexSlice[:,]]",
            "Write pd.IndexSlice[:,]",
        ),
        (
            r#"df.loc[(slice("a", "b"), slice(None), slice(3), slice(1, 9, 2)), :]"#,
            r#"df.loc[pd.IndexSlice["a":"b", :, :3, 1:9:2], :]"#,
            r#"Write pd.IndexSlice["a":"b", :, :3, 1:9:2]"#,
        ),
        (
            "df.loc[(\n    \"a\",  # region\n    (slice(None)),\n), :]",
            "df.loc[pd.IndexSlice[\n    \"a\",  # region\n    :,\n], :]",
            "pd.IndexSlice writes a selection",
        ),
    ] {
        let source = format!("{IMPORTS}{before}\n");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{before}");
        assert!(diagnostics[0].message.contains(message), "{before}");
        let (fixed, _) = apply_fixes(&source, &diagnostics, false);
        assert_eq!(fixed, format!("{IMPORTS}{after}\n"));
        assert!(check(rule, &fixed).is_empty());
    }
    for line in [
        "df.loc[(slice(*bounds), slice(None)), :]",
        "df.loc[(slice(), 1), :]",
        "df.loc[(slice(1, 2, 3, 4), 1), :]",
        "df.loc[(*keys, slice(None)), :]",
        "df.loc[(slice(\n    \"a\",  # first\n    \"b\"), 1), :]",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df.loc[("a", "x", 1), :]"#,
        r#"df.loc["a", slice(None)]"#,
        r#"df.loc[pd.IndexSlice["a", :, 1], :]"#,
        r#"df.xs(("a", slice(None)))"#,
        r#"df[("a", slice(None))]"#,
        r#"df.loc[[("a", slice(None))], :]"#,
        "def slice(x):\n    return x\ndf.loc[(\"a\", slice(None)), :]",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn tz_localize_without_dst() {
    let rule = "tz-localize-without-dst";
    for (before, after) in [
        (
            r#"local = df["time"].dt.tz_localize("Europe/Copenhagen")"#,
            r#"local = df["time"].dt.tz_localize("Europe/Copenhagen", ambiguous="infer", nonexistent="shift_forward")"#,
        ),
        (
            r#"ts.tz_localize("Europe/Copenhagen", ambiguous="NaT")"#,
            r#"ts.tz_localize("Europe/Copenhagen", ambiguous="NaT", nonexistent="shift_forward")"#,
        ),
        (
            r#"ts.tz_localize(tz="US/Eastern", nonexistent="NaT")"#,
            r#"ts.tz_localize(tz="US/Eastern", nonexistent="NaT", ambiguous="infer")"#,
        ),
        (
            r#"ts.tz_localize(f"Europe/{city}")"#,
            r#"ts.tz_localize(f"Europe/{city}", ambiguous="infer", nonexistent="shift_forward")"#,
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "tz_localize raises for a time that repeats",
        );
    }
    for line in [
        r#"s.dt.tz_localize("Europe/Copenhagen", "infer")"#,
        r#"s.dt.tz_localize("Europe/Copenhagen", **options)"#,
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"s.dt.tz_localize("UTC")"#,
        r#"s.dt.tz_localize("gmt")"#,
        r#"s.dt.tz_localize("Z")"#,
        r#"s.dt.tz_localize("Etc/GMT-1")"#,
        r#"s.dt.tz_localize("+01:00")"#,
        r#"s.dt.tz_localize("-0530")"#,
        "s.dt.tz_localize(None)",
        "s.dt.tz_localize(zone)",
        r#"s.dt.tz_localize("Europe/Copenhagen", "infer", "NaT")"#,
        r#"s.dt.tz_localize("Europe/Copenhagen", ambiguous="NaT", nonexistent="NaT")"#,
        r#"pd.Timestamp("2024-01-01").tz_localize("Europe/Copenhagen")"#,
        r#"pd.date_range(start(a(1)), periods=4).tz_localize("Europe/Copenhagen")"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn audit8a_pandas_regressions() {
    // P1 #1: read-then-head skips starred args and withholds fix on generator args and parenthesized .head/.iloc.
    assert_clean("read-then-head", "pd.read_csv(path).head(*n)");
    for line in [
        "pd.read_csv(path).head(x for x in xs)",
        "(pd.read_csv(path).head)(10)",
        "(pd.read_csv(path).iloc)[:10]",
    ] {
        assert_manual("read-then-head", line);
    }

    // P1 #2: reassign-ladder withholds fix when parenthesized multiline receiver holds a comment.
    assert_manual(
        "reassign-ladder",
        "df = df.dropna()\ndf = (\n    df  # keep note\n).rename(columns={'a': 'b'})\ndf = df.sort_values('b')",
    );

    // P1 #3: named-agg-lambda withholds fix when comment appears inside pair tuple outside lambda.
    assert_manual(
        "named-agg-lambda",
        "df.groupby('k').agg(share=('load',  # keep\n    lambda v: (v <= 1).mean()))",
    );

    // P1 #4: read-parquet-then-filter skips f-string column referencing df and withholds fix on *paths.
    assert_clean(
        "read-parquet-then-filter",
        "df = pd.read_parquet(path)\ndf = df[df[f\"{df.columns[0]}\"] >= 900_000]",
    );
    assert_manual(
        "read-parquet-then-filter",
        "df = pd.read_parquet(*paths)\ndf = df[df['id'] >= 900_000]",
    );
}

#[test]
fn unstack_without_fill() {
    let rule = "unstack-without-fill";
    for (before, after) in [
        (
            r#"table = df.groupby(["city", "grade"]).size().unstack()"#,
            r#"table = df.groupby(["city", "grade"]).size().unstack(fill_value=0)"#,
        ),
        (
            r#"df.groupby("city")["grade"].value_counts(sort=False).unstack("grade")"#,
            r#"df.groupby("city")["grade"].value_counts(sort=False).unstack("grade", fill_value=0)"#,
        ),
        (
            "df.groupby(keys).count().unstack(level=-1)",
            "df.groupby(keys).count().unstack(level=-1, fill_value=0)",
        ),
        (
            "df.groupby(keys)[\"id\"].nunique().unstack(\n    (\"a\"),  # level\n)",
            "df.groupby(keys)[\"id\"].nunique().unstack(\n    (\"a\"), fill_value=0,  # level\n)",
        ),
        (
            "df.groupby(keys).size().unstack(  # wide\n)",
            "df.groupby(keys).size().unstack(fill_value=0  # wide\n)",
        ),
    ] {
        assert_fix(rule, before, after, "Pass fill_value=0");
    }
    assert_manual(rule, "df.groupby(keys).size().unstack(k for k in keys)");
    for line in [
        "df.groupby(keys).size().unstack(fill_value=0)",
        "df.groupby(keys).size().unstack(fill_value=None)",
        "df.groupby(keys).size().unstack(-1, 0)",
        "df.groupby(keys).size().unstack(-1, sort=False)",
        "df.groupby(keys).size().unstack(*levels)",
        "df.groupby(keys).size().unstack(**options)",
        r#"df.groupby(keys)["n"].sum().unstack()"#,
        "df.size.unstack()",
        "counts.unstack()",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn value_counts_share() {
    let rule = "value-counts-share";
    for (before, after) in [
        (
            r#"shares = df["region"].value_counts() / len(df["region"])"#,
            r#"shares = df["region"].value_counts(normalize=True)"#,
        ),
        (
            "shares = (s.value_counts() / s.size).round(2)",
            "shares = (s.value_counts(normalize=True)).round(2)",
        ),
        (
            "shares = 100 * (self.df[mask].region.value_counts()\n    / len(self.df[mask].region))",
            "shares = 100 * (self.df[mask].region.value_counts(normalize=True))",
        ),
        (
            "shares = (a + b).value_counts() / len(a + b)",
            "shares = (a + b).value_counts(normalize=True)",
        ),
    ] {
        assert_fix(
            rule,
            before,
            after,
            "value_counts(normalize=True) returns the shares directly. Write ",
        );
    }
    let source = format!("{IMPORTS}s.value_counts() / s.size\n");
    assert!(
        check(rule, &source)[0]
            .message
            .ends_with("Write s.value_counts(normalize=True).")
    );
    for line in [
        "next(parts).value_counts() / len(next(parts))",
        r#"df.groupby("k")["a"].value_counts() / len(df.groupby("k")["a"])"#,
        "shares = (s.value_counts()  # rows\n    / len(s))",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"df["k"].value_counts(normalize=True)"#,
        r#"df["k"].value_counts() / len(df)"#,
        r#"df["k"].value_counts() / df["j"].size"#,
        "s.value_counts(dropna=False) / len(s)",
        "s.value_counts() // len(s)",
        "s.value_counts() * len(s)",
        "len(s) / s.value_counts()",
        "s.value_counts() / s.size()",
        "s.value_counts() / s.count()",
        "def len(x):\n    return 1\ns.value_counts() / len(s)",
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn write_through_values() {
    let rule = "write-through-values";
    let message = "The array behind a column is read-only under copy-on-write";
    for (before, after) in [
        (
            r#"df["load"].values[0] = value"#,
            r#"df.loc[df.index[0], "load"] = value"#,
        ),
        (
            r#"df["load"].to_numpy()[-1] += 1"#,
            r#"df.loc[df.index[-1], "load"] += 1"#,
        ),
        (
            r#"self.df[f"{name}_x"].values[i]: float = 2.0"#,
            r#"self.df.loc[self.df.index[i], f"{name}_x"]: float = 2.0"#,
        ),
        (
            r#"last = df["a"].values[i] = 9"#,
            r#"last = df.loc[df.index[i], "a"] = 9"#,
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"df["a"].values[1:3] = 9"#,
        r#"df["a"].values[df["a"] > 1] = 9"#,
        r#"df["a"].values[i + 1] = 9"#,
        r#"df["a"].to_numpy()[[0, 1]] = 9"#,
        "df[column].values[0] = 9",
        r#"df["a", "b"].values[0] = 9"#,
        "df.values[0, 1] = 9",
        "df.a.values[0] *= 2",
        "s.to_numpy()[0] = 9",
        r#"load()["a"].values[0] = 9"#,
        r#"next(parts).df["a"].values[0] = 9"#,
        "columns = {\"a\": s}\ncolumns[\"a\"].values[0] = 9",
        "df[\n    \"a\"  # load\n].values[0] = 9",
    ] {
        assert_manual(rule, line);
    }
    for line in [
        r#"x = df["a"].values[0]"#,
        r#"df["a"].values[0]: int"#,
        r#"df["a"].to_numpy(copy=True)[0] = 9"#,
        r#"df["a"].values[0][1] = 9"#,
        r#"df["a"].values[0].size = 9"#,
        r#"df["a"].values = 9"#,
        r#"x, df["a"].values[0] = 1, 2"#,
        r#"rows[df["a"].values[0]] = 9"#,
        "data.values()[0] = 9",
        r#"df.loc[df.index[0], "a"] = 9"#,
    ] {
        assert_clean(rule, line);
    }
}

#[test]
fn zip_over_columns() {
    let rule = "zip-over-columns";
    let message = "A loop over zipped columns runs Python once per row";
    for (before, after) in [
        (
            r#"out = [load * weight for load, weight in zip(df["load"], df["weight"])]"#,
            r#"out = (df["load"] * df["weight"]).tolist()"#,
        ),
        (
            r#"[(a - w) / 2 for (a, w) in zip(df["a"].values, df["w"].to_numpy(), strict=True)]"#,
            r#"((df["a"] - df["w"]) / 2).tolist()"#,
        ),
        (
            r#"[w for _, w in zip(self.raw_df["a"].tolist(), self.raw_df["w"])]"#,
            r#"self.raw_df["w"].tolist()"#,
        ),
        (
            "out = []\nfor a, w in zip(df[\"a\"], df[\"w\"]):\n    out.append(a * w)\nprint(out)",
            "out = (df[\"a\"] * df[\"w\"]).tolist()\nprint(out)",
        ),
    ] {
        assert_fix(rule, before, after, message);
    }
    for line in [
        r#"[[a, w] for a, w in zip(df["a"], df["w"])]"#,
        r#"[f(a, w) for a, w in zip(df["a"], df["w"])]"#,
        r#"[a * factor for a, w in zip(df["a"], df["w"])]"#,
        r#"[1 for a, w in zip(df["a"], df["w"])]"#,
        r#"[a * w for a, w in zip(df["a"], df["w"]) if a]"#,
        r#"[a * w * n for a, w in zip(df["a"], df["w"]) for n in sizes]"#,
        r#"[a * w for a, w in zip(df["a"], other_df["w"])]"#,
        r#"[a * w for a, w in zip(rows["a"].values, rows["w"].values)]"#,
        "[a * w for a, w in zip(x.tolist(), y.tolist())]",
        r#"[a * w for a, w in zip(df["a"], df["w"], strict=check())]"#,
        r#"[pair * 2 for pair in zip(df["a"], df["w"])]"#,
        r#"[a * w for a, *w in zip(df["a"], df["w"])]"#,
        r#"{a * w for a, w in zip(df["a"], df["w"])}"#,
        r#"{a: w for a, w in zip(df["a"], df["w"])}"#,
        r#"sum(a * w for a, w in zip(df["a"], df["w"]))"#,
        "[\n    a * w  # share\n    for a, w in zip(df[\"a\"], df[\"w\"])\n]",
        "for a, w in zip(df[\"a\"], df[\"w\"]):\n    print(a, w)",
        "for a, b in zip(df[\"x\", \"a\"], df[f\"{name}_b\"]):\n    print(a, b)",
    ] {
        assert_manual(rule, line);
    }
    let source = format!("{IMPORTS}x = [a for a, w in zip(df[\"a\"], df[\"w\"])]\n");
    let diagnostics = check(rule, &source);
    assert_eq!(&source[diagnostics[0].range], r#"zip(df["a"], df["w"])"#);
    for line in [
        r#"dict(zip(df["a"], df["w"]))"#,
        r#"pairs = list(zip(df["a"], df["w"]))"#,
        r#"[a for a, n in zip(df["a"], names)]"#,
        r#"[a for a, n in zip(df["a"].head(30), df["b"].head(30))]"#,
        r#"[a for a, w in zip(rows["a"], rows["w"])]"#,
        "[a for a, w in zip(df[a_name], df[w_name])]",
        r#"[a for a in zip(*df["a"])]"#,
        r#"[a for a, w in zip(df["a"], df["w"], **options)]"#,
        "[a for a, w in zip(d.values(), d.values())]",
        "[a for a in zip()]",
        r#"[a for i, (a, w) in enumerate(zip(df["a"], df["w"]))]"#,
        "df = {\"a\": [1], \"w\": [2]}\nx = [a * w for a, w in zip(df[\"a\"], df[\"w\"])]",
        "def zip(*x):\n    return x\nx = [a for a, w in zip(df[\"a\"], df[\"w\"])]",
    ] {
        assert_clean(rule, line);
    }
    let rules = RuleSet::from_selectors(&[format!("pandas/{rule}")], &[]).unwrap();
    for path in [
        "tests/helpers.py",
        "test_frame.py",
        "frame_test.py",
        "conftest.py",
    ] {
        let result = xpx::check_source(&source, Path::new(path), &rules);
        assert!(result.diagnostics.is_empty(), "{path}");
    }
}

#[test]
fn audit9b_pandas_regressions() {
    // P0: nested call trailing comma suppresses to-datetime-then-localize.
    assert_clean(
        "to-datetime-then-localize",
        r#"pd.to_datetime(load(x,)).dt.tz_localize("UTC")"#,
    );

    // P0: f-string key in sorted(df[f"v_{k}"])[0].
    assert_fix(
        "sort-then-head",
        r#"sorted(df[f"v_{k}"])[0]"#,
        r#"df[f"v_{k}"].min()"#,
        "",
    );

    // P0: embedded quote before ^ is not an anchor in str.replace.
    assert_clean("str-replace-regex-default", r#"s.str.replace("'^x", "")"#);
    assert_fix(
        "str-replace-regex-default",
        r#"s.str.replace("^x", "")"#,
        r#"s.str.replace("^x", "", regex=True)"#,
        "",
    );

    // P1: identifier-ending chain replacement separates from following keyword.
    assert_fix(
        "strftime-date-part",
        r#"x = s.dt.strftime("%Y").astype(int)if ok else 0"#,
        "x = s.dt.year if ok else 0",
        "",
    );

    // P1: report_rewrite separates from preceding keyword like `return`.
    assert_fix(
        "timedelta-per-value",
        "def f(s):\n    return(s).map(lambda d: pd.Timedelta(days=d))",
        "def f(s):\n    return pd.to_timedelta((s), unit=\"D\")",
        "",
    );

    // P1: copied receivers with bare line breaks are parenthesized.
    assert_fix(
        "sort-then-head",
        "x = sorted(df\n    [\"a\"])[0]",
        "x = (df\n    [\"a\"]).min()",
        "",
    );
    assert_fix(
        "subtract-shift",
        "x = (\n    df\n    [\"a\"] - df\n    [\"a\"].shift()\n)",
        "x = (\n    (df\n    [\"a\"]).diff()\n)",
        "",
    );
    assert_fix(
        "value-counts-share",
        "x = (\n    df\n    [\"a\"].value_counts() / len(df\n    [\"a\"])\n)",
        "x = (\n    (df\n    [\"a\"]).value_counts(normalize=True)\n)",
        "",
    );
    assert_fix(
        "zip-over-columns",
        "x = [a * w for a, w in zip(df\n    [\"a\"], df[\"w\"])]",
        "x = ((df\n    [\"a\"]) * df[\"w\"]).tolist()",
        "",
    );

    // P1: safe tuple-slice-on-levels fix withholds when comment sits inside parenthesized slice.
    assert_manual(
        "tuple-slice-on-levels",
        "x = df.loc[(\n    # keep\n    (  # keep\n        slice(None)\n    ),\n    \"a\",\n), :]",
    );
}

#[test]
fn council_pandas_and_checker_regressions() {
    // P0: competing imports from the same package must be treated as ambiguous.
    let competing = "\
if use_csv:
    from pandas import read_csv as load
else:
    from pandas import read_parquet as load
x = load(path)[[\"id\", \"price\"]]
";
    assert!(check("read-parquet-all-columns", competing).is_empty());

    // P1: late pandas import in module scope must not emit a NameError safe fix.
    let late_pd = "\
x = df.loc[(\"a\", slice(None)), :]
import pandas as pd
";
    let diags = check("tuple-slice-on-levels", late_pd);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());

    // P1: non-canonical `import pandas as p` isolates tuple-slice-on-levels from import-alias.
    let aliased = "import pandas as p\nx = df.loc[(\"a\", slice(None)), :]\n";
    let both = RuleSet::from_selectors(
        &[
            "python/import-alias".to_string(),
            "pandas/tuple-slice-on-levels".to_string(),
        ],
        &[],
    )
    .unwrap();
    let pass1 = xpx::check_source(aliased, Path::new("example.py"), &both);
    let (after1, _) = apply_fixes(aliased, &pass1.diagnostics, true);
    let pass2 = xpx::check_source(&after1, Path::new("example.py"), &both);
    let (after2, _) = apply_fixes(&after1, &pass2.diagnostics, true);
    assert!(after2.contains("import pandas\n"));
    assert!(after2.contains("pandas.IndexSlice"));
    assert!(!after2.contains("p.IndexSlice"));
}

#[test]
fn step_reads_later_column_and_step_joins_existing_column() {
    let basic = "\
import pandas as pd

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"] * frame[\"qty\"])
    return frame.join(cost)

def add_shipped_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(
        cost=frame[\"unit_cost\"] * frame[\"qty\"] + frame[\"shipping\"],
    )
    return frame.join(cost)

def bad_pipe(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_margin).pipe(add_cost).pipe(add_shipped_cost)
";
    let read_diags = check("step-reads-later-column", basic);
    assert_eq!(read_diags.len(), 1);
    assert_eq!(read_diags[0].severity, Severity::Error);
    assert!(read_diags[0].fix.is_none());
    assert_eq!(read_diags[0].location.line.get(), 3);

    let join_diags = check("step-joins-existing-column", basic);
    assert_eq!(join_diags.len(), 1);
    assert_eq!(join_diags[0].severity, Severity::Error);
    assert!(join_diags[0].fix.is_none());
    assert_eq!(join_diags[0].location.line.get(), 12);

    // Reads via pd.col and frame.loc, plus module-level sequential pipeline.
    let pd_col_and_top_level = "\
import pandas as pd

def step_read(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(x=pd.col(\"cost\") * 2)

def step_join(frame: pd.DataFrame) -> pd.DataFrame:
    extra = pd.DataFrame({\"cost\": frame.loc[:, \"unit_cost\"]}, index=frame.index)
    return frame.join(extra)

df = pd.DataFrame({\"unit_cost\": [1, 2]})
df = step_read(df)
df = step_join(df)
";
    let top_reads = check("step-reads-later-column", pd_col_and_top_level);
    assert_eq!(top_reads.len(), 1);
    assert_eq!(top_reads[0].location.line.get(), 3);
}

#[test]
fn step_order_rules_skip_conditionals_suffixes_drops_and_computed_columns() {
    // Conditional read inside `if "cost" in frame` must be skipped.
    let conditional_read = "\
import pandas as pd

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    if \"cost\" in frame:
        return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])
    return frame

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def pipeline(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_margin).pipe(add_cost)
";
    assert!(check("step-reads-later-column", conditional_read).is_empty());

    // Early return guard before join must be skipped.
    let guarded_join = "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    if \"cost\" in frame:
        return frame
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def add_cost_first(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=1)

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def pipeline(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_margin).pipe(add_cost)

def pipeline_existing(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost_first).pipe(add_cost)
";
    assert!(check("step-reads-later-column", guarded_join).is_empty());
    assert!(check("step-joins-existing-column", guarded_join).is_empty());

    // Joins with suffixes / lsuffix / rsuffix / extra positional / *args / **kwargs must be skipped.
    for join_call in [
        "frame.join(cost, lsuffix=\"_l\")",
        "frame.join(cost, rsuffix=\"_r\")",
        "frame.join(cost, suffixes=(\"_l\", \"_r\"))",
        "frame.join(cost, \"left\")",
        "frame.join(*[cost])",
        "frame.join(cost, **opts)",
    ] {
        let src = format!(
            "\
import pandas as pd

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def add_cost(frame: pd.DataFrame, opts=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return {join_call}

def add_cost_first(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=1)

def p1(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_margin).pipe(add_cost)

def p2(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost_first).pipe(add_cost)
"
        );
        assert!(
            check("step-reads-later-column", &src).is_empty(),
            "unexpected read hit for {join_call}"
        );
        assert!(
            check("step-joins-existing-column", &src).is_empty(),
            "unexpected join hit for {join_call}"
        );
    }

    // Rename, drop, or unknown step between earlier and later steps clears tracked columns.
    let with_drop_or_unknown = "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def drop_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.drop(columns=[\"cost\"])

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def read_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def p_drop(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(drop_cost).pipe(join_cost)

def p_read_drop(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(read_cost).pipe(drop_cost).pipe(join_cost)

def p_unknown(frame: pd.DataFrame, external_step) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(external_step).pipe(join_cost)
";
    assert!(check("step-joins-existing-column", with_drop_or_unknown).is_empty());
    assert!(check("step-reads-later-column", with_drop_or_unknown).is_empty());

    // Computed column names (with a later join) and literal reads with later `assign` (not `join`)
    // are each left alone independently.
    let assign_and_computed = "\
import pandas as pd

def read_computed(frame: pd.DataFrame, col: str) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[col])

def read_literal(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def add_cost_join(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def add_cost_assign(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def p1(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(read_computed, \"cost\").pipe(add_cost_join)

def p2(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(read_literal).pipe(add_cost_assign)
";
    assert!(check("step-reads-later-column", assign_and_computed).is_empty());
}

#[test]
fn step_order_council_precision_regressions() {
    // Keyword `join(other=...)` and completed prefix before `del` are detected.
    let kw_other_and_del = "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(other=cost)

def add_cost_again(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"] + 1)
    return frame.join(other=cost)

def run(df: pd.DataFrame) -> None:
    df = add_cost(df)
    df = add_cost_again(df)
    del df
";
    assert_eq!(
        check("step-joins-existing-column", kw_other_and_del).len(),
        1
    );

    // False-positive cases that succeed at runtime must all stay clean:
    for clean in [
        // Assigned `.pop("cost")` drops the column
        "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def pop_cost(frame: pd.DataFrame) -> pd.DataFrame:
    _old = frame.pop(\"cost\")
    return frame

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(pop_cost).pipe(join_cost)
",
        // `frame[KEEP]` computed projection may drop columns
        "\
import pandas as pd

KEEP = [\"unit_cost\"]

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def keep_cols(frame: pd.DataFrame) -> pd.DataFrame:
    return frame[KEEP]

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(keep_cols).pipe(join_cost)
",
        // `dropna(axis=1)` may drop columns
        "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def clean_cols(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.dropna(axis=1)

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(clean_cols).pipe(join_cost)
",
        // `pd.DataFrame(..., columns=[\"other\"])` excludes `cost`
        "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def join_other(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame({\"cost\": [1], \"other\": [2]}, columns=[\"other\"], index=frame.index)
    return frame.join(part)

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(join_other)
",
        // `pd.col("cost")` on another DataFrame is not a read of `frame`
        "\
import pandas as pd

def unrelated_col(frame: pd.DataFrame) -> pd.DataFrame:
    _ = pd.DataFrame({\"cost\": [1]}).assign(x=pd.col(\"cost\") * 2)
    return frame

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(unrelated_col).pipe(join_cost)
",
    ] {
        assert!(
            check("step-reads-later-column", clean).is_empty(),
            "unexpected read hit for:\n{clean}"
        );
        assert!(
            check("step-joins-existing-column", clean).is_empty(),
            "unexpected join hit for:\n{clean}"
        );
    }
}

#[test]
fn step_order_council_rebinding_and_mutation_regressions() {
    for clean in [
        // Conditional module rebinding of step function
        "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

if True:
    def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
        return frame

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_margin).pipe(add_cost)
",
        // Bare helper call (both parameter and same-module unknown step) invalidates lineage
        "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def strip(frame: pd.DataFrame) -> None:
    del frame[\"cost\"]

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p_param(frame: pd.DataFrame, ext) -> pd.DataFrame:
    frame = add_cost(frame)
    ext(frame)
    return join_cost(frame)

def p_local(frame: pd.DataFrame) -> pd.DataFrame:
    frame = add_cost(frame)
    strip(frame)
    return join_cost(frame)
",
        // In-expression pop in return, compound target rebinding, and aliased local frame pop
        "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def join_aliased_pop(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    alias = part
    alias.pop(\"cost\")
    return frame.join(part)

def p_return_pop(frame: pd.DataFrame) -> pd.DataFrame:
    frame = add_cost(frame)
    return join_cost(frame, frame.pop(\"cost\"))

def p_for_rebind(frame: pd.DataFrame, frames) -> pd.DataFrame:
    frame = add_cost(frame)
    for frame in frames:
        pass
    return join_cost(frame)

def p_alias_pop(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(join_aliased_pop)
",
    ] {
        assert!(
            check("step-reads-later-column", clean).is_empty(),
            "unexpected read hit for:\n{clean}"
        );
        assert!(
            check("step-joins-existing-column", clean).is_empty(),
            "unexpected join hit for:\n{clean}"
        );
    }
}

#[test]
fn step_order_tail_reset_and_early_guard_positives() {
    // Pipeline ending with `.reset_index(drop=True)`, starting after an early-return guard,
    // or using `.assign(cost=cost)` with a local arithmetic variable still reports.
    let positives = "\
import pandas as pd

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost_val = frame[\"unit_cost\"] * 2
    cost = pd.DataFrame(index=frame.index).assign(cost=cost_val)
    return frame.join(cost)

def p_tail_reset(frame: pd.DataFrame) -> pd.DataFrame:
    if frame.empty:
        return frame
    frame = add_margin(frame)
    return add_cost(frame).reset_index(drop=True)
";
    assert_eq!(check("step-reads-later-column", positives).len(), 1);

    let tail_subscript = "\
import pandas as pd

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p_tail_subscript(frame: pd.DataFrame):
    return frame.pipe(add_margin).pipe(add_cost)[\"margin\"]
";
    assert_eq!(check("step-reads-later-column", tail_subscript).len(), 1);

    let tail_numpy = "\
import pandas as pd

def add_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(margin=frame[\"price\"] - frame[\"cost\"])

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p_numpy(frame: pd.DataFrame):
    return add_cost(add_margin(frame)).to_numpy()
";
    assert_eq!(check("step-reads-later-column", tail_numpy).len(), 1);

    // Completed prefixes under trailing `.drop_duplicates()`, `.shape`, and f-string reads.
    for (rule, src) in [
        (
            "step-joins-existing-column",
            "\
import pandas as pd

def add(df: pd.DataFrame) -> pd.DataFrame:
    return df.assign(cost=1)

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(add).pipe(join).drop_duplicates()
",
        ),
        (
            "step-joins-existing-column",
            "\
import pandas as pd

def add(df: pd.DataFrame) -> pd.DataFrame:
    return df.assign(cost=1)

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    out = df.pipe(add).pipe(join).drop_duplicates()
    return out
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_loc_col(df: pd.DataFrame) -> pd.DataFrame:
    return df.loc[pd.col(\"cost\") > 0]

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(read_loc_col).pipe(join)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def filter_loc_slice(df: pd.DataFrame) -> pd.DataFrame:
    return df.loc[df[\"cost\"] > 0, :]

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(filter_loc_slice).pipe(join)
",
        ),
    ] {
        assert_eq!(
            check(rule, src).len(),
            1,
            "expected 1 hit for {rule}:\n{src}"
        );
    }
}

#[test]
fn step_order_series_and_chained_loc_positives() {
    for (rule, src) in [
        (
            "step-joins-existing-column",
            "\
from pandas import Series
import pandas as pd

def add(df: pd.DataFrame) -> pd.DataFrame:
    return df.assign(cost=1)

def join_scalar(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(Series(1, index=df.index, name=\"cost\"))

def p(df: pd.DataFrame):
    return df.pipe(add).pipe(join_scalar)
",
        ),
        (
            "step-joins-existing-column",
            "\
import pandas as pd

def add(df: pd.DataFrame) -> pd.DataFrame:
    return df.assign(cost=1)

def join_expr(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.Series(df[\"a\"] * 2, name=\"cost\"))

def p(df: pd.DataFrame):
    df = add(df)
    out = df.assign(x=(tag := 1))
    return join_expr(out)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_chain_loc_tuple(df: pd.DataFrame, other: pd.DataFrame) -> pd.DataFrame:
    df = df[df[\"a\"].isin(other[\"id\"])]
    _ = \"_\".join([\"a\", \"b\"])
    return df.assign(a=1).loc[pd.col(\"cost\") > 0, :].copy()

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame, other: pd.DataFrame):
    return df.pipe(read_chain_loc_tuple, other).pipe(join)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_chained_literal(df: pd.DataFrame) -> pd.DataFrame:
    df[\"y\"] = df.assign(a=1).loc[:, \"cost\"]
    return df

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(read_chained_literal).pipe(join)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_copy_literal(df: pd.DataFrame) -> pd.DataFrame:
    df[\"y\"] = df.copy()[\"cost\"]
    return df

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(read_copy_literal).pipe(join)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_fstr(df: pd.DataFrame) -> pd.DataFrame:
    df[\"label\"] = f\"{df['cost'].sum()}\"
    return df

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(read_fstr).pipe(join).shape
",
        ),
    ] {
        assert_eq!(
            check(rule, src).len(),
            1,
            "expected 1 hit for {rule}:\n{src}"
        );
    }
}

#[test]
fn step_order_secondary_frame_and_lookup_positives() {
    for (rule, src) in [
        (
            "step-joins-existing-column",
            "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    _ = \",\".join(frame.columns)
    return frame.assign(cost=frame[\"unit_cost\"])

def join_two_line(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index)
    cost = cost.assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p(df: pd.DataFrame):
    _unused = (df.pop(\"cost\") for _ in [1])
    return df.pipe(add_cost).pipe(join_two_line)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_col_method(df: pd.DataFrame) -> pd.DataFrame:
    return df.assign(margin=pd.col(\"cost\").abs())

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(read_col_method).pipe(join)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_nested_copy(df: pd.DataFrame) -> pd.DataFrame:
    df[\"y\"] = df.assign(cost=1)[df.copy()[\"cost\"] > 0][\"a\"]
    return df

def join(df: pd.DataFrame) -> pd.DataFrame:
    return df.join(pd.DataFrame({\"cost\": [2]}, index=df.index))

def p(df: pd.DataFrame):
    return df.pipe(read_nested_copy).pipe(join)
",
        ),
        (
            "step-reads-later-column",
            "\
import pandas as pd

def read_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(m=frame[\"cost\"])

def join_with_prices(frame: pd.DataFrame, prices: pd.DataFrame) -> pd.DataFrame:
    prices = prices.assign(unit=prices[\"p\"] * 2)
    new = pd.DataFrame(index=frame.index).assign(cost=1)
    return frame.join(new)

def p(frame: pd.DataFrame, prices: pd.DataFrame):
    frame = read_cost(frame)
    prices = prices.assign(unit=1)
    return join_with_prices(frame, prices)
",
        ),
        (
            "step-joins-existing-column",
            "\
import pandas as pd

REF = pd.read_csv(\"ref.csv\")

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    _ = frame[\"k\"].isin(REF[\"ids\"])
    return frame.assign(cost=1)

def join_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.join(pd.DataFrame({\"cost\": [2]}, index=frame.index))

def p(df: pd.DataFrame):
    return df.pipe(add_cost).pipe(join_cost)
",
        ),
    ] {
        assert_eq!(
            check(rule, src).len(),
            1,
            "expected 1 hit for {rule}:\n{src}"
        );
    }
}

#[test]
fn step_order_council_reset_by_default_regressions() {
    let clean = "\
import cleaning
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def strip(frame: pd.DataFrame) -> pd.DataFrame:
    del frame[\"cost\"]
    return frame

def middle_alias(frame: pd.DataFrame) -> pd.DataFrame:
    other = frame
    strip(other)
    return frame

def rename_cols(frame: pd.DataFrame) -> pd.DataFrame:
    other = frame
    other.columns = [\"old\"]
    return frame

def nothing(frame: pd.DataFrame) -> None:
    pass

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def join_series_row_write(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.Series([2], name=\"other\")
    part[\"cost\"] = 1
    return frame.join(part)

def p_pipe_strip(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    df.pipe(strip)
    return join_cost(df)

def p_closure(df: pd.DataFrame) -> pd.DataFrame:
    def drop_it():
        del df[\"cost\"]
    df = add_cost(df)
    drop_it()
    return join_cost(df)

def p_assert_pop(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    assert df.pop(\"cost\") is not None
    return join_cost(df)

def p_target_pop(df: pd.DataFrame, other: dict) -> pd.DataFrame:
    df = add_cost(df)
    other[len(df.pop(\"cost\"))] = 1
    return join_cost(df)

def p_module_drop(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    cleaning.drop(df, \"cost\")
    return join_cost(df)

def p_def_default(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    def inner(_=df.pop(\"cost\")):
        pass
    return join_cost(df)

def p_decorator_pop(df: pd.DataFrame, remove) -> pd.DataFrame:
    df = add_cost(df)
    @remove
    def inner():
        pass
    return join_cost(df)

def p_from_import_drop(df: pd.DataFrame) -> pd.DataFrame:
    from mypkg import cleaning as mod_clean
    df = add_cost(df)
    mod_clean.drop(df, \"cost\")
    return join_cost(df)

def p_helper_obj_drop(df: pd.DataFrame, cleaner) -> pd.DataFrame:
    df = add_cost(df)
    cleaner.drop(df, \"cost\")
    return join_cost(df)

def p_callable_indexer(df: pd.DataFrame, cb) -> pd.DataFrame:
    df = add_cost(df)
    _ = df.loc[:, cb]
    return join_cost(df)

def p_comp_attr(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    _ = [None for df.columns in [[\"unit_cost\", \"old\"]]]
    return join_cost(df)

def p_for_attr(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    for df.columns in [[\"unit_cost\", \"old\"]]:
        pass
    return join_cost(df)

def p_with_cm(df: pd.DataFrame, cm) -> pd.DataFrame:
    df = add_cost(df)
    with cm:
        pass
    return join_cost(df)

def p_assign_subscript_cb(df: pd.DataFrame, callbacks) -> pd.DataFrame:
    df = add_cost(df)
    _ = df.assign(x=callbacks[0])
    return join_cost(df)

def p_yield(df: pd.DataFrame):
    df = add_cost(df)
    yield df
    return join_cost(df)

def p_steps(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(middle_alias).pipe(join_cost)

def p_cols(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(rename_cols).pipe(join_cost)

def p_void(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    df = nothing(df)
    return join_cost(df)

def p_series(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(join_series_row_write)
";
    assert!(
        check("step-joins-existing-column", clean).is_empty(),
        "unexpected join hit for:\n{clean}"
    );
}

#[test]
fn step_order_sort_and_mutation_barrier_regressions() {
    let clean = "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def add_cost_ip(frame: pd.DataFrame) -> pd.DataFrame:
    frame[\"cost\"] = frame[\"unit_cost\"]
    return frame

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p_sort_axis_cols(df: pd.DataFrame) -> pd.DataFrame:
    return join_cost(add_cost(df).sort_index(axis=1, ignore_index=True))

def p_write_target_cb(df: pd.DataFrame, cb) -> pd.DataFrame:
    df = add_cost(df)
    df.loc[cb, \"a\"] = 1
    return join_cost(df)

def p_if_helper(df: pd.DataFrame, cleaner, flag: bool) -> pd.DataFrame:
    df = add_cost(df)
    if flag:
        cleaner.dropna(df)
    return join_cost(df)

def p_thread_join(df: pd.DataFrame, worker) -> pd.DataFrame:
    df = add_cost(df)
    worker.join(timeout=5)
    return join_cost(df)

# Conservative guard: a referenced mutating generator suppresses pipeline error reporting.
def p_gen_pop_before(df: pd.DataFrame) -> pd.DataFrame:
    g = (df.pop(\"cost\") for _ in [1])
    df = add_cost_ip(df)
    _ = g
    return join_cost(df)

def p_gen_param_star(df: pd.DataFrame, g) -> pd.DataFrame:
    df = add_cost(df)
    _ = pd.DataFrame(*g)
    return join_cost(df)

def p_alias_round(df: pd.DataFrame, helper) -> pd.DataFrame:
    df = add_cost(df)
    other = df
    helper.round(other)
    return join_cost(df)

def p_cond_sub_write(df: pd.DataFrame, other: pd.DataFrame, flag: bool) -> pd.DataFrame:
    df = add_cost(df)
    (df if flag else other).columns.values[1] = \"other\"
    return join_cost(df)

def p_if_def_ann(df: pd.DataFrame, flag: bool) -> pd.DataFrame:
    df = add_cost(df)
    if flag:
        def inner(x: df.pop(\"cost\")):
            pass
    return join_cost(df)

def p_vararg_ann(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    def inner(*args: df.pop(\"cost\")):
        pass
    return join_cost(df)

def p_boolop_indexer(df: pd.DataFrame, cb, flag: bool) -> pd.DataFrame:
    df = add_cost(df)
    _ = df.loc[flag and cb]
    return join_cost(df)

def p_df_gen_param(df: pd.DataFrame, g) -> pd.DataFrame:
    df = add_cost(df)
    _ = pd.DataFrame(g)
    return join_cost(df)

def p_isin_gen_param(df: pd.DataFrame, g) -> pd.DataFrame:
    df = add_cost(df)
    _ = df[\"unit_cost\"].isin(g)
    return join_cost(df)

def p_known_step_kwargs(df: pd.DataFrame, opts: dict) -> pd.DataFrame:
    df = add_cost(df)
    _ = add_cost(df.copy(), **opts)
    return join_cost(df)

# Conservative guard: a referenced mutating generator suppresses pipeline error reporting.
def p_gen_loc_cb(df: pd.DataFrame, cb) -> pd.DataFrame:
    g = (df.loc[cb] for _ in [1])
    df = add_cost_ip(df)
    _ = g
    return join_cost(df)
";
    assert!(
        check("step-joins-existing-column", clean).is_empty(),
        "unexpected join hit for:\n{clean}"
    );
}

#[test]
fn step_order_council_generator_and_helper_regressions() {
    let clean = "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=frame[\"unit_cost\"])

def add_cost_ip(frame: pd.DataFrame) -> pd.DataFrame:
    frame[\"cost\"] = frame[\"unit_cost\"]
    return frame

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p_df_dict_gen(df: pd.DataFrame, g) -> pd.DataFrame:
    df = add_cost(df)
    _ = pd.DataFrame({\"n\": g})
    return join_cost(df)

def p_df_list_gen(df: pd.DataFrame, g) -> pd.DataFrame:
    df = add_cost(df)
    _ = pd.DataFrame([g])
    return join_cost(df)

def p_assign_sum_cb(df: pd.DataFrame, cb) -> pd.DataFrame:
    df = add_cost(df)
    _ = df.assign(x=sum([], cb))
    return join_cost(df)

def p_assign_series_sum_cb(df: pd.DataFrame, cb) -> pd.DataFrame:
    df = add_cost(df)
    s = pd.Series([cb])
    _ = df.assign(x=s.sum())
    return join_cost(df)

def p_assign_np_max_cb(df: pd.DataFrame, cb) -> pd.DataFrame:
    import numpy as np
    df = add_cost(df)
    _ = df.assign(x=np.max([cb]))
    return join_cost(df)

def p_assign_col_max_cb(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    _ = df.assign(x=df[\"cb\"].max())
    return join_cost(df)

def p_index_max_cb(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    _ = df[df[\"callback\"].max()]
    return join_cost(df)

def p_helper_alias_box(df: pd.DataFrame, helper) -> pd.DataFrame:
    box = [df]
    df = add_cost_ip(df)
    helper.join(box)
    return join_cost(df)

def p_helper_assign_tracked(df: pd.DataFrame, helper) -> pd.DataFrame:
    df = add_cost_ip(df)
    helper.assign(target=[df])
    return join_cost(df)

def p_helper_assign_box(df: pd.DataFrame, helper) -> pd.DataFrame:
    box = [df]
    df = add_cost_ip(df)
    helper.assign(target=box)
    return join_cost(df)

def p_single_expr_helper_assign(df: pd.DataFrame, helper) -> pd.DataFrame:
    return df.pipe(add_cost_ip).pipe(join_cost, helper.assign(target=[df]))

def p_single_expr_helper_isin(df: pd.DataFrame, helper) -> pd.DataFrame:
    return df.pipe(add_cost_ip).pipe(join_cost, helper.isin([df]))

def p_helper_isin_box(df: pd.DataFrame, helper) -> pd.DataFrame:
    box = [df]
    df = add_cost_ip(df)
    helper.isin(box)
    return join_cost(df)

def p_custom_box_assign(df: pd.DataFrame, make_box) -> pd.DataFrame:
    box = make_box(df)
    df = add_cost_ip(df)
    box.assign(x=1)
    return join_cost(df)

def p_custom_box_drop(df: pd.DataFrame, make_box) -> pd.DataFrame:
    box = make_box(df)
    df = add_cost_ip(df)
    box.drop(\"cost\")
    return join_cost(df)

def p_for_unpack_it(df: pd.DataFrame, it) -> pd.DataFrame:
    df = add_cost_ip(df)
    for v, in [it]:
        pass
    return join_cost(df)

def p_assign_scalar_iloc(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost_ip(df)
    _ = df.assign(other=df.iloc[0, 0])
    return join_cost(df)

def select_int_bitor(frame: pd.DataFrame, ids) -> pd.DataFrame:
    return frame[ids | 0]

def p_int_bitor_select(df: pd.DataFrame, ids) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(select_int_bitor, ids).pipe(join_cost)

def p_df_dict_call_gen(df: pd.DataFrame, g) -> pd.DataFrame:
    df = add_cost(df)
    _ = pd.DataFrame(dict(n=g))
    return join_cost(df)

def p_dict_mutated_sub(df: pd.DataFrame, g) -> pd.DataFrame:
    data = {\"ids\": [1]}
    data[\"ids\"] = g
    df = add_cost_ip(df)
    _ = pd.DataFrame(data)
    return join_cost(df)
";
    assert!(
        check("step-joins-existing-column", clean).is_empty(),
        "unexpected join hit for:\n{clean}"
    );
}

#[test]
fn step_order_temp_assign_and_overwrite_dedup() {
    // Temporary `.assign` columns satisfy deferred `pd.col`, not eager `df["cost"]`.
    let temp_eager_err = "\
import pandas as pd

def step_eager(df: pd.DataFrame) -> pd.DataFrame:
    df[\"y\"] = df.assign(cost=1, y=df[\"cost\"])[\"y\"]
    return df

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_eager).pipe(join_cost)
";
    assert_eq!(check("step-reads-later-column", temp_eager_err).len(), 1);

    let temp_deferred_ok = "\
import pandas as pd

def step_deferred(df: pd.DataFrame) -> pd.DataFrame:
    df[\"y\"] = df.assign(cost=1).head().assign(y=pd.col(\"cost\"))[\"y\"]
    return df

def step_sub_after_assign(df: pd.DataFrame) -> pd.DataFrame:
    df[\"y\"] = df.assign(cost=1)[pd.col(\"cost\") > 0][\"a\"]
    return df

def step_join_then_col(df: pd.DataFrame, costs: pd.DataFrame) -> pd.DataFrame:
    df[\"m\"] = df.join(costs).assign(m=pd.col(\"price\") - pd.col(\"cost\"))[\"m\"]
    return df

def step_loc_after_assign(df: pd.DataFrame) -> pd.DataFrame:
    df[\"m\"] = df.assign(cost=1).loc[:, [\"cost\"]].assign(m=pd.col(\"cost\"))[\"m\"]
    return df

def step_fstr_and_list_col(df: pd.DataFrame) -> pd.DataFrame:
    return df.assign(
        text=f\"{pd.col('cost')}\",
        note=[pd.col(\"cost\")],
        is_none=pd.col(\"cost\") is None,
        in_empty=pd.col(\"cost\") in (),
        as_str=\"x\" + str(pd.col(\"cost\")),
    )

def step_join_then_read(df: pd.DataFrame, r: pd.DataFrame) -> pd.DataFrame:
    df = df.join(r)
    return df.assign(k=df[\"cost\"])

def step_loc_row_labels(df: pd.DataFrame) -> pd.DataFrame:
    _ = df.loc[\"cost\"]
    _ = df.copy().loc[[\"cost\"]]
    _ = df.assign(a=1).loc[\"cost\"]
    _ = df.loc[\"a\", \"cost\"]
    return df

def step_reset_index_col(df: pd.DataFrame) -> pd.DataFrame:
    _ = df.reset_index()[\"cost\"]
    return df

def step_scalar_cmp_and_dyn_join(df: pd.DataFrame, col_name: str) -> pd.DataFrame:
    _ = df[1 == 1][\"cost\"]
    _ = df[len(df) > 0][\"cost\"]
    _ = df[df.index.nlevels > 0][\"cost\"]
    df = df.join(pd.DataFrame({col_name: [1]}, index=df.index))
    return df.assign(k=df[\"cost\"])

def step_plain_alias_write(frame: pd.DataFrame) -> pd.DataFrame:
    base = frame.copy()
    out = frame
    out[\"cost\"] = 1
    base[\"m\"] = frame[\"cost\"]
    return base

def step_alias_rebind_frame(frame: pd.DataFrame) -> pd.DataFrame:
    raw = frame.copy()
    out = frame.copy()
    frame = out
    out[\"cost\"] = 1
    _ = frame[\"cost\"].sum()
    return raw

def join_cost(frame: pd.DataFrame, _extra=None) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame[\"unit_cost\"])
    return frame.join(cost)

def p1(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_deferred).pipe(join_cost)

def p2(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_sub_after_assign).pipe(join_cost)

def p3(df: pd.DataFrame, costs: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_join_then_col, costs).pipe(join_cost)

def p4(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_loc_after_assign).pipe(join_cost)

def p5(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_fstr_and_list_col).pipe(join_cost)

def p6(df: pd.DataFrame, r: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_join_then_read, r).pipe(join_cost)

def p7(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_loc_row_labels).pipe(join_cost)

def p8(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_reset_index_col).pipe(join_cost)

def p9(df: pd.DataFrame, col_name: str) -> pd.DataFrame:
    return df.pipe(step_scalar_cmp_and_dyn_join, col_name).pipe(join_cost)

def p10(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_plain_alias_write).pipe(join_cost)

def p11(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(step_alias_rebind_frame).pipe(join_cost)
";
    assert!(check("step-reads-later-column", temp_deferred_ok).is_empty());
}

#[test]
fn step_order_derived_temporaries_barriers_and_overwrite_dedup() {
    let multiindex_loc_write = "\
import pandas as pd

def write_mi(df: pd.DataFrame) -> pd.DataFrame:
    df.loc[\"a\", \"cost\"] = 9
    return df

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=1)

def sneaks_pop(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame({\"a\": [1]}, index=frame.index)
    part.copy().fillna(frame.pop(\"cost\"), inplace=True)
    return frame

def sneaks_subobj_attrs(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame({\"a\": [1]}, index=frame.index)
    part.attrs[\"cleaner\"].update(frame)
    return frame

def sneaks_subobj_col(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame({\"a\": [1]}, index=frame.index)
    part[\"cleaner\"].head().update(frame)
    return frame

def sneaks_at(frame: pd.DataFrame) -> pd.DataFrame:
    frame.at[0, \"cleaner\"].join(frame)
    return frame

def sneaks_iat(frame: pd.DataFrame) -> pd.DataFrame:
    frame.iat[0, 0].copy()
    return frame

def sneaks_max_join(frame: pd.DataFrame, cleaner) -> pd.DataFrame:
    part = pd.Series([cleaner], name=\"a\")
    part.max().join(frame)
    return frame

def sneaks_cell_extracts(frame: pd.DataFrame) -> pd.DataFrame:
    frame.iloc[0, 0].join(frame)
    return frame

def sneaks_loc_cell(frame: pd.DataFrame) -> pd.DataFrame:
    frame.loc[0, \"cleaner\"].copy()
    return frame

def sneaks_col_pos(frame: pd.DataFrame) -> pd.DataFrame:
    frame[\"cleaner\"][0].join(frame)
    return frame

def sneaks_custom_attr(frame: pd.DataFrame) -> pd.DataFrame:
    frame._cleaner.join(frame)
    return frame

def sneaks_ctor_iloc(frame: pd.DataFrame, cleaner) -> pd.DataFrame:
    pd.DataFrame({\"a\": [cleaner]}).iloc[0, 0].copy()
    return frame

def sneaks_series_cell(frame: pd.DataFrame, cleaner) -> pd.DataFrame:
    part = pd.Series([cleaner], index=[\"k\"], name=\"a\")
    part[\"k\"].copy()
    return frame

def sneaks_drop_gen(frame: pd.DataFrame, cols) -> pd.DataFrame:
    part = pd.DataFrame({\"x\": [1]}, index=frame.index)
    part.drop(columns=cols, inplace=True)
    return frame

def sneaks_update_cb(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame({\"x\": [1]})
    def remove(col):
        return frame.pop(\"cost\") > 0
    part.update(part.copy(), filter_func=remove)
    return frame

def sneaks_pipe_kwargs(frame: pd.DataFrame, strip) -> pd.DataFrame:
    part = pd.DataFrame({\"x\": [1]})
    part.pipe(strip, frame, **{})
    return frame

def join_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.join(pd.DataFrame({\"cost\": [1]}, index=frame.index))

def p(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(write_mi).pipe(join_cost)

def p_pop(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_pop).pipe(join_cost)

def p_subobj_attrs(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_subobj_attrs).pipe(join_cost)

def p_subobj_col(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_subobj_col).pipe(join_cost)

def p_at(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_at).pipe(join_cost)

def p_iat(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_iat).pipe(join_cost)

def p_max_join(df: pd.DataFrame, cleaner) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_max_join, cleaner).pipe(join_cost)

def p_cell_extracts(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_cell_extracts).pipe(join_cost)

def p_loc_cell(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_loc_cell).pipe(join_cost)

def p_col_pos(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_col_pos).pipe(join_cost)

def p_custom_attr(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_custom_attr).pipe(join_cost)

def p_ctor_iloc(df: pd.DataFrame, cleaner) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_ctor_iloc, cleaner).pipe(join_cost)

def p_series_cell(df: pd.DataFrame, cleaner) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_series_cell, cleaner).pipe(join_cost)

def p_drop_gen(df: pd.DataFrame, cols) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_drop_gen, cols).pipe(join_cost)

def p_pipe_max_join(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    df[\"cleaner\"].max().join(df)
    return join_cost(df)

def p_update_cb(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_update_cb).pipe(join_cost)

def p_pipe_kwargs(df: pd.DataFrame, strip) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(sneaks_pipe_kwargs, strip).pipe(join_cost)

def p_attrs(df: pd.DataFrame) -> pd.DataFrame:
    df = add_cost(df)
    df.attrs[\"cleaner\"].head().drop(df, \"cost\")
    return join_cost(df)
";
    assert!(check("step-joins-existing-column", multiindex_loc_write).is_empty());
}

#[test]
fn step_order_overwrite_dedup_and_local_aliasing() {
    // Overwritten `.assign` and duplicate dict keys emit a single overlap diagnostic.
    let dedup_assign = "\
import pandas as pd

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    out = frame.assign(cost=1)
    return out

def join_overwrite(frame: pd.DataFrame) -> pd.DataFrame:
    s = pd.Series(frame[\"unit_cost\"], name=\"cost\")
    _ = s.fillna(0)
    part = pd.DataFrame({\"cost\": [1], \"cost\": [2]}, index=frame.index).assign(cost=(frame[\"unit_cost\"] * frame[\"qty\"]).round(2))
    return frame.join(part)

def p(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(join_overwrite)

def join_local_self_assign(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame({\"a\": [1]}, index=frame.index)
    part = part.assign(cost=part[\"a\"])
    return frame.join(part)

def join_local_alias_write(frame: pd.DataFrame) -> pd.DataFrame:
    part = pd.DataFrame(index=frame.index)
    alias = part
    alias[\"cost\"] = 2
    return frame.join(part)

def p_local_self(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(join_local_self_assign)

def p_local_alias(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(add_cost).pipe(join_local_alias_write)
";
    let lines: Vec<usize> = check("step-joins-existing-column", dedup_assign)
        .into_iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![10, 18, 24]);
}

#[test]
fn step_order_recall_shapes() {
    // Arithmetic receivers, chained `pd.col`, local arithmetic variables, returned temporaries,
    // and LHS subscript conditions still report `step-reads-later-column`.
    let recall_shapes = "\
import pandas as pd

def read_arith(frame: pd.DataFrame) -> pd.DataFrame:
    margin = frame[\"price\"] - frame[\"cost\"]
    out = frame.assign(margin=margin.round(2), abs_m=(frame[\"price\"] - frame[\"cost\"]).abs())
    return out

def read_col_chain(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(m=pd.col(\"cost\").abs().round(2))

def read_col_arith(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(d=(pd.col(\"price\") - pd.col(\"cost\")).abs())

def read_lhs_loc(frame: pd.DataFrame) -> pd.DataFrame:
    frame.loc[frame[\"cost\"] > 10, \"expensive\"] = True
    return frame

def read_copy_temp(frame: pd.DataFrame) -> pd.DataFrame:
    out = frame.copy()
    out[\"x\"] = out[\"cost\"] * 2
    return out

def read_copy_assign(frame: pd.DataFrame) -> pd.DataFrame:
    out = frame.copy()
    return out.assign(x=out[\"cost\"])

def read_copy_self_assign(frame: pd.DataFrame) -> pd.DataFrame:
    out = frame.copy()
    out = out.assign(x=out[\"cost\"])
    return out

def read_dropna_chain(frame: pd.DataFrame) -> pd.DataFrame:
    frame[\"y\"] = frame.dropna()[\"cost\"]
    return frame

def read_known_join_unrelated(frame: pd.DataFrame) -> pd.DataFrame:
    frame[\"x\"] = frame.join(pd.DataFrame({\"other\": [1]}, index=frame.index))[\"cost\"]
    return frame

def read_values_mask(frame: pd.DataFrame) -> pd.DataFrame:
    _ = frame[frame[\"a\"].values > 0][\"cost\"]
    return frame

def read_head_mask(frame: pd.DataFrame) -> pd.DataFrame:
    _ = frame[frame.head(3)[\"a\"] > 0][\"cost\"]
    return frame

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.join(pd.DataFrame({\"cost\": [1]}, index=frame.index))

def p1(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_arith).pipe(add_cost)

def p2(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_col_chain).pipe(add_cost)

def p3(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_col_arith).pipe(add_cost)

def p4(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_lhs_loc).pipe(add_cost)

def p5(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_copy_temp).pipe(add_cost)

def p6(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_copy_assign).pipe(add_cost)

def p7(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_copy_self_assign).pipe(add_cost)

def p8(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_dropna_chain).pipe(add_cost)

def p9(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_known_join_unrelated).pipe(add_cost)

def p10(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_values_mask).pipe(add_cost)

def p11(df: pd.DataFrame) -> pd.DataFrame:
    return df.pipe(read_head_mask).pipe(add_cost)
";
    let lines: Vec<usize> = check("step-reads-later-column", recall_shapes)
        .into_iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 8, 11, 14, 18, 23, 27, 32, 36, 40, 44]);
}

#[test]
fn step_order_self_assign_and_fanout_terminate() {
    // Self-referential `.assign(cost=cost)` and fan-out chains terminate cleanly and still
    // detect a conflicting earlier column.
    let self_assign = "\
import pandas as pd

def seed_cost(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.assign(cost=1)

def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = frame[\"unit_cost\"] * 2
    cost = pd.DataFrame(index=frame.index).assign(cost=cost)
    return frame.join(cost)

def p(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(seed_cost).pipe(add_cost)
";
    assert_eq!(check("step-joins-existing-column", self_assign).len(), 1);

    let mut fanout = String::from("import pandas as pd\ndef s(v0):\n");
    for i in 1..=26 {
        use std::fmt::Write;
        let _ = writeln!(fanout, "    v{i} = v0.assign(a=v{}, b=v{})", i - 1, i - 1);
    }
    fanout.push_str("    return v26.join(pd.DataFrame({\"x\": [1]}))\n");
    assert!(check("step-joins-existing-column", &fanout).is_empty());

    // 2D DataFrame reductions with a single axis return a Series (non-callable) even after
    // step reassignment, while `axis=None`, `np.max(None, initial=cb, where=False)`, and
    // `%`-formatting of `pd.col(...)` stay clean.
    let p_2d_axis1 = "\
import pandas as pd

def add_cost(df):
    return df.assign(cost=1)

def join_cost(df):
    return df.join(pd.DataFrame({\"cost\": [1]}))

def p_2d_axis1(df):
    df = add_cost(df)
    df = df.assign(v=df[[\"a\", \"b\"]].max(axis=1), w=df.loc[:, [\"a\", \"b\"]].max(axis=1))
    return join_cost(df)
";
    assert_eq!(check("step-joins-existing-column", p_2d_axis1).len(), 1);

    for clean in [
        "import pandas as pd\ndef add_cost(df): return df.assign(cost=1)\ndef join_cost(df): return df.join(pd.DataFrame({\"cost\": [1]}))\ndef p(df):\n    df = add_cost(df)\n    df = df.assign(v=df.max(axis=None))\n    return join_cost(df)\n",
        "import numpy as np, pandas as pd\ndef add_cost(df): return df.assign(cost=1)\ndef join_cost(df): return df.join(pd.DataFrame({\"cost\": [1]}))\ndef p(df, cb):\n    df = add_cost(df)\n    _ = df.assign(x=np.max(None, initial=cb, where=False))\n    return join_cost(df)\n",
    ] {
        assert!(check("step-joins-existing-column", clean).is_empty());
    }

    let pct_format_col = "\
import pandas as pd
from templates import FMT

def describe(df, fmt=\"%s\"):
    template = fmt
    fmt2 = \"a\" + \"b\" + \"%s\"
    return df.assign(
        desc=\"expr: %s\" % pd.col(\"cost\"),
        desc2=template % pd.col(\"cost\"),
        desc3=fmt2 % pd.col(\"cost\"),
        desc4=(\"%s\" * 1) % pd.col(\"cost\"),
        desc5=FMT % pd.col(\"cost\"),
        desc6=FMT[\"prefix\"] % pd.col(\"cost\"),
    )

def describe_rebound(df, fmt=None):
    fmt = \"%s\"
    return df.assign(desc=fmt % pd.col(\"cost\"))

def join_cost(df):
    return df.join(pd.DataFrame({\"cost\": [1]}))

def run(df):
    return df.pipe(describe).pipe(describe_rebound).pipe(join_cost)
";
    assert!(check("step-reads-later-column", pct_format_col).is_empty());

    let col_sum_read = "\
import pandas as pd

def sum_cost(df):
    return df.assign(total=pd.col(\"cost\").sum())

def join_cost(df):
    return df.join(pd.DataFrame({\"cost\": [1]}))

def run(df):
    return df.pipe(sum_cost).pipe(join_cost)
";
    assert_eq!(check("step-reads-later-column", col_sum_read).len(), 1);

    for read_body in [
        "return df.assign(r=100 % pd.col(\"cost\"))",
        "return df.assign(r=df[\"price\"] % pd.col(\"cost\"))",
        "return df.assign(r=pd.col(\"cost\").gt(0))",
        "return df.assign(r=pd.col(\"cost\").gt(df[\"a\"]))",
        "return df.assign(r=pd.col(\"cost\").fillna(pd.col(\"a\")))",
        "return df.assign(r=pd.col(\"cost\").mean().round(1))",
        "return df.assign(r=pd.col(\"cost\").between(0, 100))",
        "return df.assign(r=pd.col(\"cost\").shift(1))",
        "return df.loc[pd.col(\"cost\").gt(0)]",
    ] {
        let src = format!(
            "import pandas as pd\ndef read(df):\n    {read_body}\ndef join_cost(df):\n    return df.join(pd.DataFrame(index=df.index).assign(cost=1))\ndef run(df):\n    return df.pipe(read).pipe(join_cost)\n"
        );
        assert_eq!(
            check("step-reads-later-column", &src).len(),
            1,
            "expected hit for {read_body}"
        );
    }

    for method in [
        ".head()",
        ".dropna()",
        ".fillna(0)",
        ".query(\"x > 0\")",
        ".query(expr=\"x > 0\")",
        ".assign(high=pd.col(\"cost\").gt(0))",
    ] {
        let src = format!(
            "import pandas as pd\ndef add_cost(df): return df.assign(cost=1)\ndef join_cost(df): return df.join(pd.DataFrame({{\"cost\": [1]}}))\ndef p(df): return df.pipe(add_cost){method}.pipe(join_cost)\n"
        );
        assert_eq!(
            check("step-joins-existing-column", &src).len(),
            1,
            "expected hit for {method}"
        );
    }
    let dropna_cols = "import pandas as pd\ndef add_cost(df): return df.assign(cost=1)\ndef join_cost(df): return df.join(pd.DataFrame({\"cost\": [1]}))\ndef p(df): return df.pipe(add_cost).dropna(axis=1).pipe(join_cost)\n";
    assert!(check("step-joins-existing-column", dropna_cols).is_empty());
}
