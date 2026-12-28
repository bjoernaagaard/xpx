//! Focused `sklearn` cases: the spec examples and the variants that the golden samples do not reach.

use std::path::Path;

use xpx::registry::RuleSet;

fn rule_set(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("sklearn/{rule}")], &[]).expect("rule must be registered")
}

/// The source text that each diagnostic marks.
fn marked<'s>(rule: &str, source: &'s str) -> Vec<&'s str> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.syntax_error.is_none(), "invalid sample: {source}");
    result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect()
}
#[test]
fn rolling_origin_requires_a_prefix_of_the_same_rows() {
    let source = "
import sklearn
import numpy as arrays
def folds(rows, k):
    blocks = arrays.array_split(rows, k + 1)
    other = arrays.array_split(data, k + 1)
    return [(rows[:blocks[i][0]], blocks[i]) for i in range(1, k + 1)]
def shadowed(arrays, rows):
    blocks = arrays.array_split(rows, k + 1)
    return rows[:blocks[i][0]]
";
    assert_eq!(
        marked("array-split-rolling-origin", source),
        ["arrays.array_split(rows, k + 1)"]
    );
}
