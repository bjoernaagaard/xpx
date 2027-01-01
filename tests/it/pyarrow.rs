use std::path::Path;

use xpx::registry::{RuleSet, Severity};

const PARQUET_RULE_ID: &str = "pyarrow/parquet-null-comparison-filter";
const CONCAT_RULE_ID: &str = "pyarrow/concat-in-loop";
const READ_PARQUET_RULE_ID: &str = "pyarrow/read-parquet-all-columns";
const EQUAL_MSG: &str = "Comparing a Parquet field to None can drop null rows. Use a field expression with is_null() to test for nulls.";
const NOT_EQUAL_MSG: &str = "Comparing a Parquet field to None can drop valid rows. Use a field expression with is_valid() to test for non-null values.";
const CONCAT_IN_LOOP_MSG: &str = "Repeated concatenation rebuilds earlier chunks or copies earlier values. If you only need the final result and can buffer independent, stable parts, concatenate once with the seed first.";
const READ_PARQUET_MSG: &str = "If you only need some columns, pass their names in columns= to read_table to avoid decoding columns you discard.";

fn assert_rule_hits(source: &str, rule_id: &str, severity: Severity, expected: &[(&str, &str)]) {
    let rules = RuleSet::from_selectors(&["pyarrow".into()], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("analysis.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    let actual: Vec<(String, String)> = result
        .diagnostics
        .into_iter()
        .map(|diag| {
            assert_eq!(diag.rule.id, rule_id);
            assert_eq!(diag.severity, severity);
            assert!(diag.fix.is_none());
            (source[diag.range].to_string(), diag.message)
        })
        .collect();
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|(span, msg)| ((*span).to_string(), (*msg).to_string()))
        .collect();
    assert_eq!(actual, expected, "{source}");
}

fn assert_hits(source: &str, expected: &[(&str, &str)]) {
    assert_rule_hits(source, PARQUET_RULE_ID, Severity::Warning, expected);
}

fn assert_concat_hits(source: &str, expected_spans: &[&str]) {
    let expected: Vec<(&str, &str)> = expected_spans
        .iter()
        .map(|&span| (span, CONCAT_IN_LOOP_MSG))
        .collect();
    assert_rule_hits(source, CONCAT_RULE_ID, Severity::Warning, &expected);
}

fn assert_read_parquet_hits(source: &str, expected_spans: &[&str]) {
    let expected: Vec<(&str, &str)> = expected_spans
        .iter()
        .map(|&span| (span, READ_PARQUET_MSG))
        .collect();
    assert_rule_hits(source, READ_PARQUET_RULE_ID, Severity::Info, &expected);
}

fn assert_disabled_selection(source: &str, rule_id: &str) {
    for (select, ignore) in [
        (vec![], vec![rule_id.into()]),
        (vec![], vec!["pyarrow".into()]),
        (vec!["pyarrow".into()], vec![rule_id.into()]),
        (vec!["python".into()], vec![]),
    ] {
        let rules = RuleSet::from_selectors(&select, &ignore).unwrap();
        let result = xpx::check_source(source, Path::new("analysis.py"), &rules);
        assert!(result.syntax_error.is_none());
        assert!(
            result.diagnostics.iter().all(|d| d.rule.id != rule_id),
            "{result:?}"
        );
    }
}

#[test]
fn golden_fixture_spans_and_messages() {
    let source =
        include_str!("../fixtures/curated/samples/pyarrow/parquet_null_comparison_filter.py");
    assert_hits(
        source,
        &[
            (r#"("x", "=", None)"#, EQUAL_MSG),
            (r#"("x", "!=", None)"#, NOT_EQUAL_MSG),
            (r#"("x", "==", None)"#, EQUAL_MSG),
            (r#"("y", "!=", None)"#, NOT_EQUAL_MSG),
            (r#"("x", "=", None)"#, EQUAL_MSG),
        ],
    );
}

#[test]
fn detects_additional_import_forms_and_decoded_operators_in_source_order() {
    assert_hits(
        r#"import pyarrow as pa
import pyarrow.parquet
from pyarrow import parquet
from pyarrow.parquet import ParquetDataset as DS, read_table as rt

pa.parquet.read_table(path, filters=[("a", "==" , None), ("b", ">", 0)])
pyarrow.parquet.ParquetDataset(path, filters=[[("c", "!=", None), ("d", "=", 1)], [("e", "=", None)]])
parquet.filters_to_expression([("f", "=" "=", None), ("g", r"!=", None)])
rt(path, columns=["x"], filters=[("h", "\x3d", None)])
DS(path, filters=[("i", "!=", None)])
"#,
        &[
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
        r#"import pyarrow.parquet as pq
from pyarrow.parquet import filters_to_expression as pred
import pandas as pd

pred([("x", "<", None)])
pred([("x", " = ", None)])
pred([("x", "is", None)])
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

self_rec().read_table(path, filters=[("x", "=", None)])
x = x.copy()
x.read_table(path, filters=[("x", "=", None)])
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
    assert_disabled_selection(
        r#"import pyarrow.parquet as pq
pq.read_table(path, filters=[("x", "=", None)])
"#,
        PARQUET_RULE_ID,
    );
    assert_disabled_selection(
        "import pyarrow as pa
for part in tables:
    out = pa.concat_tables([out, part])
",
        CONCAT_RULE_ID,
    );
    assert_disabled_selection(
        r#"import pyarrow.parquet as pq
pq.read_table(path).select(["id", "value"])
"#,
        READ_PARQUET_RULE_ID,
    );
}

#[test]
fn concat_in_loop_golden_fixture_spans_and_messages() {
    let source = include_str!("../fixtures/curated/samples/pyarrow/concat_in_loop.py");
    assert_concat_hits(
        source,
        &["pa.concat_tables([out, part])", "join((values, batch))"],
    );
}

#[test]
fn concat_in_loop_detects_import_forms_and_nested_loops() {
    assert_concat_hits(
        "import pyarrow
import pyarrow as pa
from pyarrow import concat_tables
from pyarrow import concat_arrays as join

for part in tables:
    out = pyarrow.concat_tables((out, part))

for arr in arrays:
    acc = pa.concat_arrays([acc, arr])

for part in [*tables]:
    out = concat_tables([out, part])

for part in [t1, t2]:
    out = pa.concat_tables([out, part])

for part in ((tmp := n) for n in items):
    arr = pa.concat_arrays([arr, part])

for group in groups:
    for batch in group:
        values = join((values, batch))
",
        &[
            "pyarrow.concat_tables((out, part))",
            "pa.concat_arrays([acc, arr])",
            "concat_tables([out, part])",
            "pa.concat_tables([out, part])",
            "pa.concat_arrays([arr, part])",
            "join((values, batch))",
        ],
    );
}

#[test]
fn concat_in_loop_skips_non_matching_loop_and_call_shapes() {
    assert_concat_hits(
        "import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.table as pt

async def f():
    async for part in tables:
        out = pa.concat_tables([out, part])

for part in tables:
    out = pa.concat_tables([out, part])
else:
    done()

while parts:
    out = pa.concat_tables([out, part])

for i, part in enumerate(tables):
    out = pa.concat_tables([out, part])

for obj.part in tables:
    out = pa.concat_tables([out, obj.part])

for part in tables:
    out = other = pa.concat_tables([out, part])

for part in tables:
    self.out = pa.concat_tables([self.out, part])

for part in tables:
    out: pa.Table = pa.concat_tables([out, part])

for part in tables:
    part = pa.concat_tables([part, part])

for part in []:
    out = pa.concat_tables([out, part])

for part in ():
    out = pa.concat_tables([out, part])

for part in [one]:
    out = pa.concat_tables([out, part])

for part in (one,):
    out = pa.concat_tables([out, part])

for part in {one}:
    out = pa.concat_tables([out, part])

for part in ((out := pa.array([n])) for n in (1, 2)):
    out = pa.concat_arrays([out, part])

for part in (p for n in (1, 2) if (out := reset(n))):
    out = pa.concat_arrays([out, part])

for part in (out := tables):
    out = pa.concat_tables([out, part])

for part in tables:
    out = pa.concat_tables([out, part, extra])

for part in tables:
    out = pa.concat_tables([out])

for part in tables:
    out = pa.concat_tables([*out, part])

for part in tables:
    out = pa.concat_tables([out, *part])

for part in tables:
    out = pa.concat_tables(*args)

for part in tables:
    out = pa.concat_tables([out, transform(part)])

for part in tables:
    out = pa.concat_tables([out, part], promote=True)

for part in tables:
    out = pa.concat_tables([out, part], **kwargs)

for part in tables:
    out = pa.concat_tables(tables=[out, part])

for part in tables:
    out = pa.concat_tables(out, part)

for part in tables:
    out = pt.concat_tables([out, part])

for part in frames:
    df = pd.concat([df, part])

for part in arrays:
    arr = np.concatenate([arr, part])
",
        &[],
    );
}

#[test]
fn concat_in_loop_guards_imports_shadowing_reassignment_relative_and_scopes() {
    assert_concat_hits(
        "import pyarrow as pa
from pyarrow import concat_arrays as join

class Clean:
    out = seed
    for part in tables:
        out = pa.concat_tables([out, part])

def local_import(seed, tables):
    import pyarrow as local_pa
    out = seed
    for part in tables:
        out = local_pa.concat_arrays((out, part))

def param_shadow(pa, join):
    for part in tables:
        out = pa.concat_tables([out, part])
    for batch in batches:
        values = join((values, batch))

def late_local():
    for part in tables:
        out = pa.concat_tables([out, part])
    pa = fake

def loop_target_shadows():
    for pa in tables:
        out = pa.concat_tables([out, pa])

def accum_shadows():
    for part in tables:
        pa = pa.concat_tables([pa, part])

def type_param[pa]():
    for part in tables:
        out = pa.concat_tables([out, part])

class Collision:
    for part in tables:
        out = pa.concat_tables([out, part])
    pa = fake

def self_rec():
    return self_rec()

for part in tables:
    out = self_rec().concat_tables([out, part])
x = x.copy()
for part in tables:
    out = x.concat_tables([out, part])
",
        &[
            "pa.concat_tables([out, part])",
            "local_pa.concat_arrays((out, part))",
        ],
    );

    for negative in [
        "for part in tables:\n    out = pa.concat_tables([out, part])\n",
        "from .pyarrow import concat_tables as join\nfor part in tables:\n    out = join([out, part])\n",
        "import pyarrow as pa\nfrom .pyarrow import concat_tables as join\nfor part in tables:\n    out = join([out, part])\n",
        "import pyarrow as pa\nfrom compat import *\nfor part in tables:\n    out = pa.concat_tables([out, part])\n",
        "from pyarrow import concat_arrays as join\njoin = other\nfor batch in batches:\n    values = join((values, batch))\n",
        "from pyarrow import concat_arrays as join\ndef rebind():\n    global join\n    join = other\nfor batch in batches:\n    values = join((values, batch))\n",
        "import pyarrow as pa\nif alt:\n    import other as pa\nfor part in tables:\n    out = pa.concat_tables([out, part])\n",
    ] {
        assert_concat_hits(negative, &[]);
    }
}

#[test]
fn read_parquet_all_columns_golden_fixture_spans_and_messages() {
    let source = include_str!("../fixtures/curated/samples/pyarrow/read_parquet_all_columns.py");
    assert_read_parquet_hits(
        source,
        &[
            r#"pq.read_table(path).select(["id", "value"])"#,
            r#"read(source=path).select(("value", "id"))"#,
        ],
    );
}

#[test]
fn read_parquet_all_columns_detects_import_forms_chained_tail_and_decoded_strings() {
    assert_read_parquet_hits(
        r#"import pyarrow as pa
import pyarrow.parquet
from pyarrow import parquet
from pyarrow.parquet import read_table as load

pa.parquet.read_table(path).select(["id"]).to_pandas()
pyarrow.parquet.read_table(source=path).select(("only",))
parquet.read_table(path).select(["a" "b", r"c"])
load(path).select(["id", "value"]).select(["id"])
"#,
        &[
            r#"pa.parquet.read_table(path).select(["id"])"#,
            r#"pyarrow.parquet.read_table(source=path).select(("only",))"#,
            r#"parquet.read_table(path).select(["a" "b", r"c"])"#,
            r#"load(path).select(["id", "value"])"#,
        ],
    );
}

#[test]
fn read_parquet_all_columns_skips_non_matching_reader_and_selector_shapes() {
    assert_read_parquet_hits(
        r#"import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq
from pyarrow.parquet import read_table as read

pq.read_table(path, columns=["id"]).select(["id"])
pq.read_table(path, filters=terms).select(["id"])
pq.read_table(path, schema=schema).select(["id"])
pq.read_table(path, memory_map=True).select(["id"])
pq.read_table(path, **opts).select(["id"])
pq.read_table(source=path, **opts).select(["id"])
pq.read_table(*paths).select(["id"])
pq.read_table(**opts).select(["id"])
pq.read_table(other=path).select(["id"])
pq.read_table().select(["id"])
pq.read_table(path).combine_chunks().select(["id"])
pq.ParquetFile(path).read().select(["id"])
pq.ParquetDataset(path).read().select(["id"])
pq.read_pandas(path).select(["id"])
pa.read_table(path).select(["id"])
pd.read_parquet(path).select(["id"])
pq.read_table(path).select(["s.x"])
pq.read_table(path).select(["s\x2ex"])
pq.read_table(path).select(["."])
pq.read_table(path).select([""])
pq.read_table(path).select(["id", ""])
pq.read_table(path).select(["id", "id"])
pq.read_table(path).select(["a" "b", "ab"])
pq.read_table(path).select(["\x69d", "id"])
pq.read_table(path).select([0])
pq.read_table(path).select([b"id"])
pq.read_table(path).select([f"id"])
pq.read_table(path).select(["a" + "b"])
pq.read_table(path).select([])
pq.read_table(path).select(())
pq.read_table(path).select({"id"})
pq.read_table(path).select("id")
pq.read_table(path).select(names)
pq.read_table(path).select(["id", *more])
pq.read_table(path).select(*cols)
pq.read_table(path).select(columns=["id"])
pq.read_table(path).select(["id"], **kw)
pq.read_table(path).select(["id"], extra)
pq.read_table(path).select()
table = read(path)
table.select(["id"])
other.read_table(path).select(["id"])
"#,
        &[],
    );
}

#[test]
fn read_parquet_all_columns_guards_imports_shadowing_reassignment_relative_and_scopes() {
    assert_read_parquet_hits(
        r#"import pyarrow.parquet as pq
from pyarrow.parquet import read_table as read

class Clean:
    table = pq.read_table(path).select(["ok"])

def local_import(path):
    import pyarrow.parquet as local_pq
    return local_pq.read_table(path).select(("local",))

def param_shadow(pq, read):
    pq.read_table(path).select(["id"])
    read(path).select(["id"])

def late_local():
    pq.read_table(path).select(["id"])
    pq = fake

def type_param[pq]():
    pq.read_table(path).select(["id"])

class Collision:
    table = pq.read_table(path).select(["id"])
    pq = fake

def self_rec():
    return self_rec()

self_rec().select(["id"])
x = x.copy()
x.select(["id"])
"#,
        &[
            r#"pq.read_table(path).select(["ok"])"#,
            r#"local_pq.read_table(path).select(("local",))"#,
        ],
    );

    for negative in [
        r#"pq.read_table(path).select(["id"])"#,
        r#"from .pyarrow import parquet as pq
pq.read_table(path).select(["id"])"#,
        r#"import pyarrow as pa
from .parquet import read_table
read_table(path).select(["id"])"#,
        r#"import pyarrow.parquet as pq
from compat import *
pq.read_table(path).select(["id"])"#,
        r#"from pyarrow.parquet import read_table as read
read = fake
read(path).select(["id"])"#,
        r#"from pyarrow.parquet import read_table as read
def rebind():
    global read
    read = fake
read(path).select(["id"])"#,
        r#"import pyarrow.parquet as pq
if alt:
    import other.parquet as pq
pq.read_table(path).select(["id"])"#,
    ] {
        assert_read_parquet_hits(negative, &[]);
    }
}
