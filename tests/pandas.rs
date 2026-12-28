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
