use std::path::Path;
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::RuleSet;
use xpx::types::{TypeUncertainty, check_source_hermetic};

mod arrays;

const COLLECT: &str = "polars/polars-collect-in-loop";

fn findings(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.into()], &[]).expect("typed selector");
    let result = check_source_hermetic(source, Path::new("example.py"), &rules, &Config::default());
    assert!(
        result.io_error.is_none() && result.syntax_error.is_none(),
        "{result:?}"
    );
    for diagnostic in &result.diagnostics {
        assert_eq!(diagnostic.rule.id, rule);
        assert!(!diagnostic.evidence.is_empty());
        for evidence in &diagnostic.evidence {
            assert_ne!(&source[evidence.range], "");
            let Fact::Type(fact) = &evidence.fact else {
                panic!("expected type evidence for {rule}");
            };
            assert!(
                fact.matched && fact.uncertainty == TypeUncertainty::None,
                "{fact:?}"
            );
        }
    }
    result.diagnostics
}

#[test]
fn collect_requires_a_lazy_receiver_and_repeated_execution() {
    let source = r"
import polars as pl
lf = pl.LazyFrame()
lf.collect()
for i in range(3):
    lf.collect()
xs = [lf.collect() for i in range(3)]
ys = [v for v in lf.collect()]
zs = (lf.collect() for i in range(3))
while lf.collect():
    break
def f(unknown, mixed: pl.LazyFrame | pl.DataFrame):
    for i in range(3):
        unknown.collect()
        mixed.collect()
        pl.DataFrame().collect()
        def inner():
            lf.collect()
";
    let diagnostics = findings(COLLECT, source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [6, 7, 10]
    );
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2, "{fixed}");
    assert_eq!(fixed.matches("pl.collect_all(").count(), 2);
    assert_eq!(findings(COLLECT, &fixed).len(), 1);
}

#[test]
fn disk_and_unsaved_stdin_use_the_same_imported_type() {
    use std::process::Command;
    let project = super::TempWorkspace::new("collect");
    project.write(
        "helper.py",
        "import polars as pl\ndef frame(): return pl.LazyFrame()\n",
    );
    let source = "import polars\nfrom helper import frame\nfor _ in range(2): frame().collect()\n";
    let file = project.write("consumer.py", source);
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_xpx"));
        cmd.current_dir(project.path())
            .args(["check", "--format", "json", "--select", COLLECT])
            .args(args);
        if args.contains(&"-") {
            cmd.stdin(std::fs::File::open(&file).expect("stdin"));
        }
        let output = cmd.output().expect("check");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).expect("JSON");
        assert_eq!(report[0]["rule"], COLLECT);
        output.stdout
    };
    run(&["-", "--stdin-filename", "virtual.py"]);
    for name in ["a.py", "b.py", "c.py"] {
        project.write(name, source);
    }
    assert_eq!(run(&["--jobs", "1", "."]), run(&["--jobs", "4", "."]));
}

const DIAGONAL: &str = "numpy/matmul-diagonal";

#[test]
fn broadcast_is_safe_only_for_proven_values_and_compatible_shapes() {
    let source = r"
import numpy as np
a = np.eye(2)
v = np.ones(2)
a @ np.diag(v)
np.diag(v**2) @ (a + a)
np.ones((2, 1)) @ np.diag(v)
(a
 .T) @ np.diag(v)
np.array([[-0.0, 1.0]]) @ np.diag(v)
np.empty((2, 2)) @ np.diag(v)
a @ np.diag(np.ones(2, dtype=int))
a @ np.diag(unknown)
a @ np.diag(a)
def shadow(np):
    return np.eye(2) @ np.diag(np.ones(2))
";
    let diagnostics = findings(DIAGONAL, source);
    assert_eq!(diagnostics.len(), 5, "{diagnostics:?}");
    assert!(diagnostics[2..].iter().all(|d| d.fix.is_none()));
    let (fixed, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 2, "{fixed}");
    assert!(fixed.contains("a * v\n(v**2)[:, None] * (a + a)"));
    assert_eq!(findings(DIAGONAL, &fixed).len(), 3);
}

#[test]
fn diagonal_contractions_are_unsafe_and_preserve_operands() {
    let source = r"
import numpy as n
n.diagonal(a @ b.T)
n.trace(n.dot(a, b.T))
n.diag(a @ b)
n.diagonal(n.dot(a, b))
n.diag(a @ b, 1)
n.trace(n.dot(a, b, out))
def shadow(n):
    return n.diag(a @ b)
";
    let diagnostics = findings(DIAGONAL, source);
    assert_eq!(diagnostics.len(), 3);
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(
        r#"n.einsum("ij,ij->i", a, b)
n.einsum("ij,ji->", a, b.T)
n.einsum("ij,ji->i", a, b)"#
    ));
    assert!(findings(DIAGONAL, &fixed).is_empty());
}

#[test]
fn real_venv_rule_parity_when_configured() {
    let Some(venv) = std::env::var_os("XPX_PHASE0_REAL_VENV") else {
        return;
    };
    for (rule, sample, count) in [
        (COLLECT, "polars/lazy.py", 1),
        (DIAGONAL, "numpy/reductions-and-linalg.py", 8),
        ("numpy/einsum-optimize", "numpy/reductions-and-linalg.py", 3),
        ("numpy/indexed-sum-loop", "numpy/axis-reduce.py", 2),
        ("numpy/norm-by-hand", "numpy/reductions-and-linalg.py", 5),
        (
            "numpy/sort-then-select",
            "numpy/reductions-and-linalg.py",
            15,
        ),
        (
            "numpy/sum-of-products",
            "numpy/reductions-and-linalg.py",
            10,
        ),
        ("numpy/where-shortcut", "numpy/reductions-and-linalg.py", 9),
        ("python/float-around-number", "python/float_dtype.py", 2),
        ("python/same-type-conversion", "python/float_dtype.py", 3),
        ("python/same-type-conversion", "python/style.py", 3),
        (TEMPLATE, "plotly/data_ink.py", 4),
        (TEMPLATE, "plotly/default_look.py", 1),
        (TEMPLATE, "plotly/default_look_go.py", 1),
        (TEMPLATE, "plotly/pandas_backend.py", 1),
        (TEMPLATE, "plotly/pandas_backend_look.py", 1),
    ] {
        let Some(path) = super::curated_sample(sample) else {
            continue;
        };
        let source = std::fs::read_to_string(&path).expect("sample");
        let expected = findings(rule, &source);
        assert_eq!(expected.len(), count, "{sample}");
        let options = xpx::CheckOptions {
            rule_set: RuleSet::from_selectors(&[rule.into()], &[]).expect("selector"),
            python: Some((&venv).into()),
            config: Config::default_with_root(path.parent().expect("project")),
            ..xpx::CheckOptions::default()
        };
        let result = xpx::check_source_with_options(&source, &path, &options);
        assert!(
            result.io_error.is_none() && result.syntax_error.is_none(),
            "{result:?}"
        );
        let edits = |diagnostics: Vec<Diagnostic>| {
            diagnostics
                .into_iter()
                .map(|d| (d.range, d.fix))
                .collect::<Vec<_>>()
        };
        assert_eq!(edits(result.diagnostics), edits(expected), "{sample}");
    }
}

const TEMPLATE: &str = "plotly/default-template";

#[test]
fn explicit_template_requires_a_plotly_target_or_unanimous_callers() {
    let source = r"
from plotly import express as px
import plotly.graph_objects as go
def style(fig):
    fig.update_layout(template='seaborn')
def mixed(fig):
    fig.update_layout(template='plotly')
def unknown(fig):
    fig.update_layout(template='ggplot2')
def shadow(px):
    px.scatter(template='plotly')
style(px.scatter())
style(go.Figure())
mixed(go.Figure())
mixed(object())
go.Figure(layout_template='ggplot2')
go.Layout(template='plotly_white')
";
    let diagnostics = findings(TEMPLATE, source);
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    assert_eq!(&source[diagnostics[0].range], "'seaborn'");
    let Fact::Type(proof) = &diagnostics[0].evidence[0].fact else {
        panic!("expected a caller-proven figure");
    };
    assert!(
        proof
            .note
            .as_deref()
            .is_some_and(|s| s.contains("2 intra-file caller")),
        "{proof:?}"
    );
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert!(findings(TEMPLATE, &fixed).is_empty());
}

#[test]
fn implicit_theme_requires_a_plot_area_and_a_complete_import_walk() {
    let source = "import plotly.express as px\nimport plotly.graph_objects as go\n";
    for body in [
        "px.pie()\ngo.Figure(go.Table())",
        "Trace = go.Pie\ngo.Figure(Trace(values=[1]))",
        "go.Figure(list(map(go.Pie, data)))",
        "go.Figure().add_pie(values=[1])",
        "px.scatter()\nimport streamlit",
        "px.scatter().update_layout(plot_bgcolor='white')",
        "from .missing import theme\npx.scatter()",
        "def f(px): return px.scatter()",
        "px.unknown()",
        "px.unknown(template='plotly')",
    ] {
        let input = format!("{source}{body}\n");
        assert!(findings(TEMPLATE, &input).is_empty(), "{body}");
    }
    let input = format!("{source}px.scatter(hovertemplate='x')\ngo.Figure()\n");
    let diagnostics = findings(TEMPLATE, &input);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(&input[diagnostics[0].range], "import plotly.express as px");
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn first_party_shadows_cannot_prove_library_facts() {
    let project = super::TempWorkspace::new("shadowed");
    for (name, rule, source) in [
        ("numpy", DIAGONAL, "import numpy as np\nnp.diag(a @ b)\n"),
        (
            "polars",
            COLLECT,
            "import polars as pl\nfor _ in range(2): pl.LazyFrame().collect()\n",
        ),
        (
            "plotly",
            TEMPLATE,
            "import plotly.express as px\npx.scatter(template='plotly')\n",
        ),
    ] {
        project.write(&format!("{name}.py"), "class LazyFrame: pass\n");
        let path = project.write("test.py", source);
        let options = xpx::CheckOptions {
            rule_set: RuleSet::from_selectors(&[rule.into()], &[]).expect("selector"),
            config: Config::default_with_root(project.path()),
            ..xpx::CheckOptions::default()
        };
        let report = xpx::check_source_with_options(source, &path, &options);
        assert!(
            report.io_error.is_none() && report.syntax_error.is_none(),
            "{report:?}"
        );
        assert!(report.diagnostics.is_empty(), "{report:?}");
    }
}

#[test]
fn two_diagonal_operands_report_one_product() {
    let source = "import numpy as np\nv = np.ones(2)\nx = np.diag(v) @ np.diag(v)\n";
    let diagnostics = findings(DIAGONAL, source);
    assert_eq!(diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 1, "{fixed}");
    assert!(findings(DIAGONAL, &fixed).is_empty());
}

#[test]
fn diagonal_edits_preserve_token_boundaries_and_multiline_grouping() {
    for (before, after) in [
        ("return(np.diag(v)) @ a", "return v[:, None] * a"),
        ("return(a) @ np.diag(v)", "return a * v"),
        (
            "return a @ np.diag(v)if ok else a",
            "return (a * v)if ok else a",
        ),
        ("return a @ np.diag(v\n .T)", "return (a * v\n .T)"),
        (
            "return np.diag(v\n .T) @ a",
            "return ((v\n .T)[:, None] * a)",
        ),
        (
            "return (np\n .eye(2)) @ np.diag(v)",
            "return (np\n .eye(2) * v)",
        ),
        ("return a @ np.diag(a\n [0])", "return (a * a\n [0])"),
    ] {
        let source = format!(
            "import numpy as np\ndef f(ok):\n    a = np.eye(2)\n    v = np.ones(2)\n    {before}\n"
        );
        let (fixed, count) = apply_fixes(&source, &findings(DIAGONAL, &source), false);
        assert_eq!(count, 1, "{source}");
        assert_eq!(fixed, source.replace(before, after));
        assert!(findings(DIAGONAL, &fixed).is_empty());
    }
    let source = "import numpy as np\ndef f(a, b): return(np).diag(a @ b)\n";
    let (fixed, count) = apply_fixes(source, &findings(DIAGONAL, source), true);
    assert_eq!(count, 1);
    assert!(fixed.contains("return np.einsum("), "{fixed}");
    assert!(findings(DIAGONAL, &fixed).is_empty());
}

#[test]
fn broadcast_requires_unmodified_operands_and_runtime_evaluation() {
    for body in [
        "result = a @ np.diag(v) if a.fill(np.inf) is None else None",
        "Transform() @ a\na @ np.diag(v)",
        "a + Transform()\na @ np.diag(v)",
        "Transform() == a\na @ np.diag(v)",
        "x: Annotated[int, a @ np.diag(v)]",
        "np.diag = lambda v: np.zeros((2, 2))\na @ np.diag(v)",
    ] {
        let source = format!(
            r"from __future__ import annotations
from typing import Annotated
import numpy as np
class Transform:
    __array_priority__ = 1000
    def __matmul__(self, x):
        x.fill(np.inf)
    __radd__ = __eq__ = __matmul__
a = np.eye(2)
v = np.ones(2)
{body}
"
        );
        let diagnostics = findings(DIAGONAL, &source);
        assert_eq!(diagnostics.len(), 1, "{body}");
        assert!(diagnostics[0].fix.is_none(), "{body}");
    }
}

#[test]
fn batching_keeps_live_targets_and_only_counts_eager_enclosing_loops() {
    let source = r"
import polars as pl
lf = pl.LazyFrame()
for i in range(3):
    lf.collect()
print(i)
for j in range(3):
    sum(q.collect().height for q in [lf])
    def nested():
        return sum(lf.collect().height for k in range(2))
def batch(frame):
    return[frame.collect() for i in range(2)]
batch(lf)
class Example:
    for index in range(2):
        lf.collect()
[sum(lf.collect().height for q in [lf]) for j in range(2)]
";
    let diagnostics = findings(COLLECT, source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [5, 8, 12, 16, 17],
        "{diagnostics:?}"
    );
    assert!(diagnostics[0].fix.is_none());
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1, "{fixed}");
    assert!(fixed.contains("return pl.collect_all("), "{fixed}");
    assert_eq!(findings(COLLECT, &fixed).len(), 4);
}

#[test]
fn pandas_backend_requires_a_consistent_file_wide_choice() {
    let source = r"
import pandas as pd
from pandas import set_option
def draw():
    return pd.DataFrame().plot.line()
set_option('plotting.backend', 'plotly')
pd.options.plotting.backend = 'plotly'
";
    let diagnostics = findings(TEMPLATE, source);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        &source[diagnostics[0].range],
        "set_option('plotting.backend', 'plotly')"
    );
    let source = source.replace("pd.options.plotting.backend = 'plotly'", "");
    for draw in ["line()", "line(template='seaborn')"] {
        let input = source.replace("line()", draw);
        assert_eq!(findings(TEMPLATE, &input).len(), 1);
        for conflict in [
            "pd.options.plotting.backend = 'matplotlib'",
            "set_option('plotting.backend', unknown)",
            "set_option(key, 'matplotlib')",
            "other(backend='matplotlib')",
        ] {
            let input = input.replace("def draw", &format!("{conflict}\ndef draw"));
            assert!(findings(TEMPLATE, &input).is_empty(), "{input}");
        }
        assert!(findings(TEMPLATE, &format!("{input}other(backend=backend)\n")).is_empty());
    }
}

#[test]
fn plotly_trace_chains_preserve_the_figure_type() {
    let source = r"
import plotly.graph_objects as go
go.Figure().add_box(x=[1, 2]).update_layout(template='ggplot2')
go.Figure().add_histogram(x=[1, 2]).update_layout(template='seaborn')
";
    let diagnostics = findings(TEMPLATE, source);
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    assert_eq!(&source[diagnostics[0].range], "'ggplot2'");
    assert_eq!(&source[diagnostics[1].range], "'seaborn'");
}

#[test]
fn graph_uses_its_own_import() {
    let source = "import plotly.express as px\nimport plotly.graph_objects as go\ngo.Figure().add_pie().add_scatter()\n";
    let diagnostics = findings(TEMPLATE, source);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        &source[diagnostics[0].range],
        "import plotly.graph_objects as go"
    );
}

#[test]
fn cli_renders_type_evidence_at_the_proven_expressions() {
    let project = super::TempWorkspace::new("evidence");
    project.write(
        "example.py",
        r"import numpy as np
import polars as pl
import plotly.express as px
lf = pl.LazyFrame()
for i in range(2):
    lf.collect()
a = np.eye(2)
v = np.ones(2)
a @ np.diag(v)
def style(fig):
    fig.update_layout(template='plotly')
style(px.scatter())
",
    );
    let run = |format| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_xpx"))
            .current_dir(project.path())
            .args([
                "check",
                "--no-config",
                "--format",
                format,
                "--select",
                &[COLLECT, DIAGONAL, TEMPLATE].join(","),
                "example.py",
            ])
            .output()
            .expect("check");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    let pretty = run("pretty");
    let items: Vec<serde_json::Value> = serde_json::from_str(&run("json")).expect("JSON");
    assert_eq!(items.len(), 3);
    for (item, rule) in items.iter().zip([COLLECT, DIAGONAL, TEMPLATE]) {
        assert_eq!(item["rule"], rule);
        let proofs = item["evidence"].as_array().expect("typed evidence");
        assert_eq!(proofs.len(), if rule == DIAGONAL { 2 } else { 1 });
        for proof in proofs {
            assert_eq!(proof["kind"], "type");
            assert_eq!(proof["matched"], true);
            assert_eq!(proof["uncertainty"], "none");
            let location = &proof["location"];
            let summary = proof["display_summary"].as_str().expect("type summary");
            let note = format!(
                "{}:{}: inferred type `{summary}`",
                location["line"], location["column"]
            );
            assert!(pretty.contains(&note), "{pretty}");
        }
    }
    assert_eq!(
        items[0]["evidence"][0]["matched_fqns"][0]["name"],
        "LazyFrame"
    );
    assert_eq!(items[2]["evidence"][0]["matched_fqns"][0]["name"], "Figure");
    assert!(pretty.contains("proven via 1 intra-file caller"));
}

#[test]
fn edits_preserve_f_string_delimiters_and_debug_text() {
    let source = r#"
import numpy as np
a = np.eye(2)
v = np.ones(2)
f"{np.diag(a @ a)}"
f"{a @ np.diag(v)=}"
f"{(a @ np.diag(v)).shape=}"
f"{a @ np.diag(v)}"
"#;
    let reports = findings(DIAGONAL, source);
    assert_eq!(reports.len(), 4, "{reports:?}");
    assert!(reports[..3].iter().all(|d| d.fix.is_none()));
    let (fixed, count) = apply_fixes(source, &reports, true);
    assert_eq!(count, 1);
    assert!(fixed.ends_with("f\"{a * v}\"\n"), "{fixed}");
    assert_eq!(findings(DIAGONAL, &fixed).len(), 3);
    for source in [
        r#"import plotly.express as px
f"{px.scatter(template='plotly')}"
"#,
        r#"import pandas as pd
pd.options.plotting.backend = 'plotly'
f"{pd.DataFrame().plot.line(template='plotly')}"
"#,
    ] {
        let reports = findings(TEMPLATE, source);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].fix.is_none());
    }
}

#[test]
fn skip_contractions_of_known_nonmatrices_and_incompatible_broadcasts() {
    let source = r"
import numpy as np
a = np.eye(2)
v = np.ones(2)
t = np.ones((2, 2, 2))
np.diag(np.dot(a, v))
np.diag(v @ v)
np.diag(t @ t)
np.trace(np.dot(v, a))
np.diag(t @ unknown)
np.diag(unknown @ v)
np.diag(v) @ np.ones((1, 2))
";
    assert!(findings(DIAGONAL, source).is_empty());
}

#[test]
fn broadcast_needs_stable_values_and_row_major_layout() {
    for setup in [
        "a = np.eye(2)\nbox = [a] * 2\nbox[0][0, 0] = np.inf",
        "a = np.eye(2)\nbox = 2 * (a,)\nbox[0][0, 0] = np.inf",
        "a = np.eye(2)\nbox = [] + [a]\nbox[0][0, 0] = np.inf",
        "a = np.eye(2)\nbox = ([a] * 2) or []\nbox[0][0, 0] = np.inf",
        "a = np.eye(2)\na[0 if (box := [a]) else 1].T + 1\nbox[0][0, 0] = np.inf",
        "a = np.eye(2)\nnp.diag(a).base[0, 0] = np.inf",
        "a = np.eye(2)\nx = np.diag(a)\nx.base[0, 0] = np.inf",
        "a = np.array([[1., 2.], [3., 4.]]).T",
        "a = np.eye(2).T + np.eye(2).T",
        "a = np.asarray(np.eye(2).T)",
        "a = np.eye(2)[:, ::-1]",
    ] {
        let source = format!("import numpy as np\n{setup}\n(a @ np.diag(np.ones(2))).ravel('K')\n");
        let diagnostics = findings(DIAGONAL, &source);
        assert_eq!(diagnostics.len(), 1, "{source}");
        assert!(diagnostics[0].fix.is_none(), "{source}");
    }
    let source = r"
import numpy as np
v = np.ones(2)
np.ones((2, 2), order='F') @ np.diag(v)
np.eye(2).transpose() @ np.diag(v)
np.eye(2).swapaxes(0, 1) @ np.diag(v)
";
    assert_eq!(apply_fixes(source, &findings(DIAGONAL, source), false).1, 0);
}

#[test]
fn broadcast_rejects_shared_rows_converted_to_arrays() {
    for copy in ["rows * 2", "rows + []", "rows.copy()"] {
        let source = format!(
            "import numpy as np\nrows = [[1., 1.]]\nbox = {copy}\nbox[0][0] = np.inf\nnp.array(rows) @ np.diag(np.ones(2))\n"
        );
        assert_eq!(
            apply_fixes(&source, &findings(DIAGONAL, &source), false).1,
            0,
            "{source}"
        );
    }
}

#[test]
fn broadcast_requires_non_boolean_indices_and_dimensions() {
    for product in [
        "a @ np.diag(a[i])",
        "np.diag(a[:, i]) @ np.eye(2)",
        "np.ones((i, 2)) @ np.diag(v)",
        "np.eye(i, 2) @ np.diag(v)",
    ] {
        let source = format!(
            "import numpy as np\ndef f(i: int):\n    a = np.eye(2)\n    v = np.ones(2)\n    return {product}\nf(True)\n"
        );
        assert_eq!(
            apply_fixes(&source, &findings(DIAGONAL, &source), false).1,
            0,
            "{source}"
        );
    }

    let source = r"
import numpy as np
i = 0
a = np.eye(2)
mask = a * 2 > a + 1
a @ np.diag(a[i])
";
    assert_eq!(apply_fixes(source, &findings(DIAGONAL, source), false).1, 1);
}

#[test]
fn plotly_follows_pandas_callers_and_imported_options() {
    let imported = "from pandas import options, DataFrame\noptions.plotting.backend = 'plotly'\nDataFrame().plot.line()";
    assert_eq!(findings(TEMPLATE, imported).len(), 1);
    assert!(findings(TEMPLATE, &format!("{imported}\ndef f(): import plotly")).is_empty());
    let source = "import pandas as pd\npd.options.plotting.backend = 'plotly'\ndef draw(df): return df.plot.line()\ndraw(pd.DataFrame())";
    let reports = findings(TEMPLATE, source);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].evidence[0].range, reports[0].range);
    assert!(
        reports[0].evidence[1]
            .fact
            .to_string()
            .contains("proven via 1 intra-file caller")
    );
}

#[test]
fn edits_keep_observable_loop_targets_and_interpolation_spelling() {
    let source = r#"
import polars as pl
lf = pl.LazyFrame()
f"{[lf.collect() for x in range(2)]=}"
t"{[lf.collect() for x in range(2)]}"
def outer():
    i = 0
    def inner():
        nonlocal i
        for i in range(2):
            lf.collect()
    global j
    for j in range(2):
        lf.collect()
"#;
    let reports = findings(COLLECT, source);
    assert_eq!(reports.len(), 4, "{reports:?}");
    assert!(reports.iter().all(|d| d.fix.is_none()), "{reports:?}");
    let source = r#"
import numpy as np
a = np.eye(2)
v = np.ones(2)
t"{a @ np.diag(v)}"
"#;
    let reports = findings(DIAGONAL, source);
    assert_eq!(reports.len(), 1);
    assert!(reports[0].fix.is_none());
}

#[test]
fn collect_recognizes_stored_and_long_lazy_pipelines() {
    let source = format!(
        "import polars as pl
class State: pass
s = State()
lf = pl.LazyFrame()
s.lf = lf
{}
for _ in range(3):
    s.lf.collect()
    lf = lf.filter(True)
    lf.collect()
",
        "lf = lf.filter(True)\n".repeat(24)
    );
    assert_eq!(findings(COLLECT, &source).len(), 2);
}

#[test]
fn backend_proves_implicit_theme_even_with_unknown_plot_receiver() {
    let head = "import pandas as pd\nraw = pd.DataFrame()\n";
    let select = "pd.options.plotting.backend = 'plotly'";
    for draw in [
        "raw.dropna().plot.line()",
        "raw['b'].plot.hist()",
        "def draw(df): return df.plot.line()",
    ] {
        let source = format!(
            "{head}def setup(): pd.set_option('plotting.backend', 'plotly')\n{select}\n{draw}\n"
        );
        let reports = findings(TEMPLATE, &source);
        assert_eq!(reports.len(), 1, "{source}");
        assert_eq!(&source[reports[0].range], select);
        assert_eq!(reports[0].evidence[0].range, reports[0].range);
        assert!(reports[0].fix.is_none());
    }
    for setup in [
        "def setup(): pd.options.plotting.backend = 'plotly'",
        "def reset(): pd.options.plotting.backend = 'other'\npd.options.plotting.backend = 'plotly'",
    ] {
        let source = format!("{head}{setup}\nraw.plot.line()\n");
        assert!(findings(TEMPLATE, &source).is_empty(), "{source}");
    }
    let source = format!("{head}{select}\nclass Other: pass\nOther().plot.line()\n");
    assert!(findings(TEMPLATE, &source).is_empty());
}
