use std::path::Path;

use xpx::registry::{RuleSet, Severity};

const EQUAL_MSG: &str = "Comparing a Parquet field to None can drop null rows. Use a field expression with is_null() to test for nulls.";
const NOT_EQUAL_MSG: &str = "Comparing a Parquet field to None can drop valid rows. Use a field expression with is_valid() to test for non-null values.";

fn check_pyarrow(source: &str) -> Vec<(String, String)> {
    let rules = RuleSet::from_selectors(&["pyarrow".into()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("analysis.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result
        .diagnostics
        .into_iter()
        .map(|diag| {
            assert_eq!(diag.rule.id, "pyarrow/parquet-null-comparison-filter");
            assert_eq!(diag.severity, Severity::Warning);
            assert!(diag.fix.is_none());
            (source[diag.range].to_string(), diag.message)
        })
        .collect()
}

fn assert_hits(source: &str, expected: &[(&str, &str)]) {
    let actual = check_pyarrow(source);
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|(span, msg)| ((*span).to_string(), (*msg).to_string()))
        .collect();
    assert_eq!(actual, expected, "{source}");
}

#[test]
fn detects_three_apis_operators_dnf_and_exact_spans_in_source_order() {
    assert_hits(
        r#"import pyarrow.parquet as pq
import pyarrow as pa
import pyarrow.parquet
from pyarrow import parquet
from pyarrow.parquet import (
    ParquetDataset as DS,
    filters_to_expression as pred,
    read_table as rt,
)

pq.read_table(path, filters=[("x", "=", None)])
pq.ParquetDataset(path, filters=[[("x", "!=", None)], [("id", "=", 13)]])
pred([("x", "==", None), ("y", "!=", None)])
pred(filters=[("x", "=", None)])
pa.parquet.read_table(path, filters=[("a", "==" , None), ("b", ">", 0)])
pyarrow.parquet.ParquetDataset(path, filters=[[("c", "!=", None), ("d", "=", 1)], [("e", "=", None)]])
parquet.filters_to_expression([("f", "=" "=", None), ("g", r"!=", None)])
rt(path, columns=["x"], filters=[("h", "\x3d", None)])
DS(path, filters=[("i", "!=", None)])
"#,
        &[
            (r#"("x", "=", None)"#, EQUAL_MSG),
            (r#"("x", "!=", None)"#, NOT_EQUAL_MSG),
            (r#"("x", "==", None)"#, EQUAL_MSG),
            (r#"("y", "!=", None)"#, NOT_EQUAL_MSG),
            (r#"("x", "=", None)"#, EQUAL_MSG),
            (r#"("a", "==" , None)"#, EQUAL_MSG),
            (r#"("c", "!=", None)"#, NOT_EQUAL_MSG),
            (r#"("e", "=", None)"#, EQUAL_MSG),
            (r#"("f", "=" "=", None)"#, EQUAL_MSG),
            (r#"("g", r"!=", None)"#, NOT_EQUAL_MSG),
            (r#"("h", "\x3d", None)"#, EQUAL_MSG),
            (r#"("i", "!=", None)"#, NOT_EQUAL_MSG),
        ],
    );
}

#[test]
fn ignores_non_null_comparison_filters_and_positional_read_table_args() {
    assert_hits(
        r#"import pyarrow.compute as pc
import pyarrow.parquet as pq
from pyarrow.parquet import filters_to_expression as pred
import pandas as pd

pq.read_table(path, filters=pc.field("x").is_null())
pq.read_table(path, filters=pc.field("x").is_valid())
pq.read_table(path, filters=[("x", "in", [None])])
pred([("x", "not in", [None])])
pred([("x", "<", None)])
pred([("x", " = ", None)])
pred([("x", "is", None)])
pred([("x", "=", "None")])
pred([("x", op, None)])
pred([(col, "=", None)])
pred([(b"x", "=", None)])
pred([("x", b"=", None)])
pred([("x", f"=", None)])
pred([("x", "=", value)])
pred(filters)
pq.read_table(path, [("x", "=", None)])
pq.ParquetDataset(path, [("x", "=", None)])
pd.read_parquet(path, filters=[("x", "=", None)])
standalone = ("x", "=", None)
_ = x == None
"#,
        &[],
    );
}

#[test]
fn rejects_malformed_mixed_unpacked_dynamic_and_variadic_containers() {
    assert_hits(
        r#"import pyarrow.parquet as pq
from pyarrow.parquet import filters_to_expression as pred

pred([])
pred([[]])
pred([[("x", "=", None)], []])
pred([("x", "=", None), [("y", "=", 1)]])
pred([[("x", "=", None)], ("y", "=", 1)])
pred([[[("x", "=", None)]]])
pred([*terms, ("x", "=", None)])
pred([[*terms, ("x", "=", None)]])
pred([(*pair, None)])
pred([("x", *rest)])
pred([(*a, "=", None)])
pred([("x", "="), ("y", "=", None)])
pred([("x", "=", None, 1)])
pred([(), ("x", "=", None)])
pred([term, ("x", "=", None)])
pred([[("x", "=", None)], branch])
pred((("x", "=", None),))
pred([(("x", "=", None),)])
pq.read_table(path, *args, filters=[("x", "=", None)])
pq.read_table(path, filters=[("x", "=", None)], **kwargs)
pred([("x", "=", None)], **kwargs)
pred(*args)
"#,
        &[],
    );
}

#[test]
fn guards_imports_shadowing_reassignment_relative_and_scopes() {
    assert_hits(
        r#"import pyarrow.parquet as pq
from pyarrow.parquet import filters_to_expression as pred

class Clean:
    table = pq.read_table(path, filters=[("ok", "=", None)])

def local_import(path):
    import pyarrow.parquet as local_pq
    return local_pq.read_table(path, filters=[("local", "!=", None)])

def param_shadow(pq, pred):
    pq.read_table(path, filters=[("x", "=", None)])
    pred([("x", "=", None)])

def late_local():
    pq.read_table(path, filters=[("x", "=", None)])
    pq = fake

def type_param[pq]():
    pq.read_table(path, filters=[("x", "=", None)])

class Collision:
    table = pq.read_table(path, filters=[("x", "=", None)])
    pq = fake

def self_rec():
    return self_rec()

x = x.copy()
"#,
        &[
            (r#"("ok", "=", None)"#, EQUAL_MSG),
            (r#"("local", "!=", None)"#, NOT_EQUAL_MSG),
        ],
    );

    for negative in [
        r#"pq.read_table(path, filters=[("x", "=", None)])"#,
        r#"from .pyarrow import parquet as pq
pq.read_table(path, filters=[("x", "=", None)])"#,
        r#"import pyarrow as pa
from .parquet import read_table
read_table(path, filters=[("x", "=", None)])"#,
        r#"import pyarrow as pa
from .pyarrow import parquet as pq
pq.read_table(path, filters=[("x", "=", None)])"#,
        r#"import pyarrow.parquet as pq
from compat import *
pq.read_table(path, filters=[("x", "=", None)])"#,
        r#"import pyarrow.parquet as pq
pq = fake
pq.read_table(path, filters=[("x", "=", None)])"#,
        r#"from pyarrow.parquet import filters_to_expression as pred
def rebind():
    global pred
    pred = fake
pred([("x", "=", None)])"#,
        r#"import pyarrow.parquet as pq
if alt:
    import other.parquet as pq
pq.read_table(path, filters=[("x", "=", None)])"#,
    ] {
        assert_hits(negative, &[]);
    }
}

#[test]
fn respects_disabled_rule_and_pack_selection() {
    let source = r#"import pyarrow.parquet as pq
pq.read_table(path, filters=[("x", "=", None)])
"#;
    for (select, ignore) in [
        (
            vec![],
            vec!["pyarrow/parquet-null-comparison-filter".into()],
        ),
        (vec![], vec!["pyarrow".into()]),
        (
            vec!["pyarrow".into()],
            vec!["pyarrow/parquet-null-comparison-filter".into()],
        ),
        (vec!["python".into()], vec![]),
    ] {
        let rules = RuleSet::from_selectors(&select, &ignore).unwrap();
        let result = xpx::check_source(source, Path::new("analysis.py"), &rules);
        assert!(result.syntax_error.is_none());
        assert!(
            result
                .diagnostics
                .iter()
                .all(|d| d.rule.id != "pyarrow/parquet-null-comparison-filter"),
            "{result:?}"
        );
    }
}
