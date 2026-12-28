use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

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
