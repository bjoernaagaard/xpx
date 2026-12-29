use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("xpx-notebooks-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn code(source: &str) -> Value {
    json!({
        "cell_type": "code",
        "execution_count": 1,
        "metadata": {},
        "outputs": [{"name": "stdout", "output_type": "stream", "text": ["kept\n"]}],
        "source": source.split_inclusive('\n').collect::<Vec<_>>(),
    })
}

fn code_with_id(id: &str, source: &str) -> Value {
    let mut cell = code(source);
    cell["id"] = json!(id);
    cell
}

fn markdown(source: &str) -> Value {
    json!({"cell_type": "markdown", "metadata": {}, "source": source})
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "json! literals read better by value"
)]
fn notebook(cells: Vec<Value>, metadata: Value) -> String {
    json!({"cells": cells, "metadata": metadata, "nbformat": 4, "nbformat_minor": 5}).to_string()
}

/// The import is in cell 2 and the finding in cell 4, after a line magic, a cell magic, a shell
/// escape and a non-ASCII name. The finding's cell has no stored ID.
fn cross_cell_notebook() -> String {
    notebook(
        vec![
            markdown("# Title"),
            code_with_id(
                "imports",
                "%matplotlib inline\nimport pandas as pd\n!pip list",
            ),
            code_with_id("frame", "%%time\ndf = pd.DataFrame({'pair': [[1, 2]]})\n"),
            code("é = 1\nfiles = !ls\nparts = df['pair'].apply(pd.Series)"),
        ],
        json!({"language_info": {"name": "python"}}),
    )
}

fn xpx(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xpx"))
        .current_dir(cwd)
        .arg("check")
        .args(args)
        .output()
        .expect("run xpx")
}

fn xpx_stdin(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xpx"))
        .args(["check", "--no-config", "-", "--stdin-filename", "in.ipynb"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xpx");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait for xpx")
}

fn stdout_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).expect("valid JSON on stdout")
}

fn stdout_text(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("UTF-8 stdout")
}

const SELECT: &[&str] = &["--no-config", "--select", "pandas/apply-pd-series"];

fn check_format(dir: &Path, format: &str) -> Output {
    let args = [SELECT, &["--format", format, "nb.ipynb"]].concat();
    let out = xpx(dir, &args);
    assert_eq!(out.status.code(), Some(1), "{format}: {out:?}");
    out
}

#[test]
fn evidence_uses_its_own_cell_and_rejects_spans_across_cells() {
    use xpx::diagnostic::{Evidence, Fact, OutputFormat, format_diagnostics};
    use xpx::registry::RuleSet;
    use xpx::text_size::{TextRange, TextSize};

    let path = PathBuf::from("facts.ipynb");
    let rules = RuleSet::from_selectors(&["pandas/apply-pd-series".into()], &[]).expect("rule");
    let result = xpx::check_source(&cross_cell_notebook(), &path, &rules);
    let source = result.source.expect("notebook source");
    let start = TextSize::try_from(source.find("pd.DataFrame").expect("constructor")).expect("u32");
    let mut summary = xpx::CheckSummary {
        diagnostics: result.diagnostics,
        ..xpx::CheckSummary::default()
    };
    summary.sources.insert(path.clone(), source);
    summary
        .notebooks
        .insert(path, result.notebook.expect("map"));
    let diag = &mut summary.diagnostics[0];
    diag.evidence.push(Evidence::new(
        TextRange::at(start, 12.into()),
        Fact::Note("constructor".into()),
    ));
    diag.evidence.push(Evidence::new(
        TextRange::new(start, diag.range.end()),
        Fact::Note("crosses cells".into()),
    ));
    let rendered = format_diagnostics(&summary, OutputFormat::Json, false);
    let items: Value = serde_json::from_str(&rendered).expect("JSON");
    assert_eq!(items[0]["cell"], 4);
    assert_eq!(
        items[0]["evidence"],
        json!([
            {
                "kind": "note", "note": "constructor", "cell": 3, "cell_id": "frame",
                "start": 12, "end": 24, "location": {"line": 2, "column": 6},
                "end_location": {"line": 2, "column": 18}
            },
            {"kind": "note", "note": "crosses cells"}
        ])
    );
    let pretty = format_diagnostics(&summary, OutputFormat::Pretty, false);
    assert!(pretty.contains("cell 3:2:6: constructor"), "{pretty}");
    assert!(pretty.contains("crosses cells"), "{pretty}");
    assert!(!pretty.contains("%%time"), "{pretty}");

    summary.notebooks.clear();
    let rendered = format_diagnostics(&summary, OutputFormat::Json, false);
    let unmapped: Value = serde_json::from_str(&rendered).expect("JSON");
    assert_eq!(
        unmapped[0]["evidence"][0],
        json!({"kind": "note", "note": "constructor"})
    );
}

#[test]
fn imports_resolve_across_cells_with_cell_coordinates_in_every_format() {
    let dir = temp_dir("formats");
    fs::write(dir.join("nb.ipynb"), cross_cell_notebook()).expect("write notebook");

    let items = stdout_json(&check_format(&dir, "json"));
    assert_eq!(items.as_array().map(Vec::len), Some(1), "{items}");
    let item = &items[0];
    assert_eq!(item["rule"], "pandas/apply-pd-series");
    assert_eq!(
        (&item["cell"], &item["line"], &item["column"]),
        (&json!(4), &json!(3), &json!(9))
    );
    // Byte offsets are relative to the cell source, where `é` takes two bytes.
    let source = "é = 1\nfiles = !ls\nparts = df['pair'].apply(pd.Series)";
    let offset = |key: &str| {
        usize::try_from(item[key].as_u64().expect("offset")).expect("offset fits in usize")
    };
    assert_eq!(
        &source[offset("start")..offset("end")],
        "df['pair'].apply(pd.Series)"
    );
    // `ruff_notebook` generates an ID for this cell, which is not in the file.
    assert!(item.get("cell_id").is_none(), "{item}");
    assert_eq!(item["fixable"], true);
    assert_eq!(item["fix"]["applicability"], "unsafe");
    let edit = &item["fix"]["edits"][0];
    assert_eq!(edit["start"], item["start"]);
    assert_eq!(edit["end"], item["end"]);
    assert_eq!(edit["location"], json!({"line": 3, "column": 9}));
    assert_eq!(edit["end_location"], json!({"line": 3, "column": 36}));
    assert_eq!(
        edit["content"],
        "pd.DataFrame(df['pair'].tolist(), index=df['pair'].index)"
    );

    let concise = stdout_text(&check_format(&dir, "concise"));
    assert!(concise.starts_with("nb.ipynb:cell 4:3:9: [pandas/apply-pd-series] "));

    let pretty = stdout_text(&check_format(&dir, "pretty"));
    assert!(pretty.contains("nb.ipynb:cell 4:3:9"), "{pretty}");
    assert!(pretty.contains("3 │ parts = "), "{pretty}");

    let github = stdout_text(&check_format(&dir, "github"));
    assert!(github.contains("nb.ipynb,title=xpx (pandas/apply-pd-series)::"));
    assert!(github.contains("::nb.ipynb:cell 4:3:9: [pandas/apply-pd-series] "));

    let sarif = stdout_json(&check_format(&dir, "sarif"));
    let result = &sarif["runs"][0]["results"][0];
    let location = &result["locations"][0];
    assert_eq!(
        location["physicalLocation"]["region"],
        json!({"startLine": 1, "startColumn": 1})
    );
    assert_eq!(location["logicalLocations"], json!([{"name": "cell 4"}]));
    assert_eq!(
        location["properties"],
        json!({"cell": 4, "startLine": 3, "startColumn": 9, "endLine": 3, "endColumn": 36})
    );
    assert!(
        result["message"]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("cell 4:3:9: "))
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn syntax_errors_stay_in_their_cell() {
    let broken = notebook(
        vec![
            code("import pandas as pd"),
            code_with_id("open", "x = 1\nfoo("),
            code("y = 2"),
        ],
        json!({}),
    );
    let out = xpx_stdin(&["--format", "json"], &broken);
    assert_eq!(out.status.code(), Some(1));
    let items = stdout_json(&out);
    assert_eq!(items.as_array().map(Vec::len), Some(1), "{items}");
    assert_eq!(items[0]["kind"], "syntax-error");
    assert_eq!(
        (&items[0]["cell"], &items[0]["cell_id"]),
        (&json!(2), &json!("open"))
    );
    assert_eq!(
        (&items[0]["line"], &items[0]["column"]),
        (&json!(2), &json!(5))
    );

    let concise = xpx_stdin(&["--format", "concise"], &broken);
    assert!(String::from_utf8_lossy(&concise.stderr).contains("in.ipynb:cell 2:2:5: syntax error"));

    let sarif = stdout_json(&xpx_stdin(&["--format", "sarif"], &broken));
    let location =
        &sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0]["locations"][0];
    assert_eq!(location["properties"]["cell"], 2);
    assert!(location["physicalLocation"].get("region").is_none());
}

#[test]
fn notebooks_without_python_are_clean_and_malformed_ones_fail() {
    let python = json!({"language_info": {"name": "python"}});
    for clean in [
        notebook(vec![], python.clone()),
        notebook(vec![markdown("# only prose")], python.clone()),
        notebook(vec![code(""), code("\n")], python),
        notebook(
            vec![code("library(x) <- 1")],
            json!({"language_info": {"name": "R"}}),
        ),
    ] {
        let out = xpx_stdin(&["--format", "json"], &clean);
        assert_eq!(out.status.code(), Some(0), "{clean}: {out:?}");
        assert_eq!(stdout_json(&out), json!([]));
    }

    for bad in [
        "",
        "def broken(:\n",
        "{}",
        r#"{"cells": [], "metadata": {}, "nbformat": 3, "nbformat_minor": 0}"#,
    ] {
        let out = xpx_stdin(&["--format", "json"], bad);
        assert_eq!(out.status.code(), Some(2), "{bad}: {out:?}");
        let items = stdout_json(&out);
        assert_eq!(items.as_array().map(Vec::len), Some(1));
        assert_eq!(items[0]["kind"], "io-error");
    }
}

#[test]
fn safe_fixes_preserve_non_code_cells_outputs_and_metadata() {
    let dir = temp_dir("safe");
    let path = dir.join("nb.ipynb");
    let mut imports = code_with_id("imports", "%matplotlib inline\nimport typing as typing");
    imports["metadata"] = json!({"collapsed": true, "tags": ["keep"], "custom": {"nested": 2}});
    imports["execution_count"] = json!(17);
    imports["outputs"] = json!([
        {"output_type": "display_data", "data": {"text/plain": "α"}, "metadata": {}},
        {"output_type": "stream", "name": "stderr", "text": ["warning\n"]}
    ]);
    let mut last = code_with_id("later", "%%time\n!ls\nimport os as os\n");
    last["execution_count"] = Value::Null;
    let input = notebook(
        vec![
            json!({"id":"title", "cell_type":"markdown", "metadata":{}, "source":"# Title"}),
            imports,
            json!({"id":"raw", "cell_type":"raw", "metadata":{"a":1}, "source":"not python!"}),
            code_with_id("shell", "%%bash\nimport os as os\necho $HOME"),
            code_with_id("empty", ""),
            last,
        ],
        json!({"language_info":{"name":"python","version":"3.13"}, "custom":{"a":[1,2]}}),
    );
    let mut expected: Value = serde_json::from_str(&input).expect("fixture");
    expected["cells"][1]["source"] = json!(["%matplotlib inline\n", "import typing"]);
    expected["cells"][5]["source"] = json!(["%%time\n", "!ls\n", "import os\n"]);
    fs::write(&path, &input).expect("write fixture");
    let out = xpx(
        &dir,
        &[
            "--no-config",
            "--select",
            "python/import-alias",
            "--fix",
            "--show-fixes",
            "nb.ipynb",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Fixed 2 issue(s)"));
    let fixed = fs::read_to_string(&path).expect("read fixed notebook");
    assert_eq!(
        serde_json::from_str::<Value>(&fixed).expect("fixed JSON"),
        expected
    );
    let stdin = xpx_stdin(&["--fix", "--select", "python/import-alias"], &input);
    assert_eq!(stdin.status.code(), Some(0));
    assert_eq!(stdout_text(&stdin), fixed);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unsafe_fix_is_opt_in_and_diff_previews_notebook_json() {
    let dir = temp_dir("unsafe");
    let path = dir.join("nb.ipynb");
    let input = cross_cell_notebook();
    fs::write(&path, &input).expect("write fixture");
    let run = |extra: &[&str]| xpx(&dir, &[SELECT, extra, &["nb.ipynb"]].concat());
    let pretty = stdout_text(&run(&["--show-fixes", "--format", "pretty"]));
    assert!(pretty.contains("help: unsafe autofix"), "{pretty}");
    assert!(
        pretty.contains("3 - parts = df['pair'].apply(pd.Series)"),
        "{pretty}"
    );
    assert!(pretty.contains("3 + parts = pd.DataFrame("), "{pretty}");
    assert!(!pretty.contains("%matplotlib"), "{pretty}");

    let safe = run(&["--fix"]);
    assert_eq!(safe.status.code(), Some(1));
    let safe_diff = run(&["--diff"]);
    assert_eq!(safe_diff.status.code(), Some(1));
    assert_eq!(safe_diff.stdout, b"");
    assert_eq!(fs::read_to_string(&path).expect("read"), input);
    let diff = run(&["--diff", "--unsafe-fixes", "--show-fixes"]);
    assert_eq!(diff.status.code(), Some(1));
    let patch = stdout_text(&diff);
    assert!(
        patch.starts_with("--- nb.ipynb\n+++ nb.ipynb\n@@"),
        "{patch}"
    );
    assert!(patch.contains("parts = pd.DataFrame("), "{patch}");
    assert!(String::from_utf8_lossy(&diff.stderr).contains("Would fix 1 issue"));
    assert_eq!(fs::read_to_string(&path).expect("read"), input);
    let stdin_diff = xpx_stdin(
        &[
            "--diff",
            "--unsafe-fixes",
            "--select",
            "pandas/apply-pd-series",
        ],
        &input,
    );
    assert_eq!(stdin_diff.status.code(), Some(1));
    assert_eq!(
        stdout_text(&stdin_diff),
        patch.replace("nb.ipynb", "in.ipynb")
    );

    let out = run(&["--fix", "--unsafe-fixes"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let fixed: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("JSON");
    assert_eq!(
        fixed["cells"][3]["source"],
        json!([
            "é = 1\n",
            "files = !ls\n",
            "parts = pd.DataFrame(df['pair'].tolist(), index=df['pair'].index)"
        ])
    );
    assert_eq!(run(&["--diff", "--unsafe-fixes"]).status.code(), Some(0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unchanged_notebooks_arent_rewritten_even_when_ruff_would_add_ids() {
    let dir = temp_dir("unchanged");
    let path = dir.join("nb.ipynb");
    for input in [
        notebook(vec![code("x = 1")], json!({})),
        notebook(vec![markdown("# prose")], json!({})),
        notebook(
            vec![code("import typing as typing")],
            json!({"language_info":{"name":"R"}}),
        ),
    ] {
        let input = format!("  {input}\r\n");
        fs::write(&path, &input).expect("write");
        let file = fs::File::options().write(true).open(&path).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .expect("set mtime");
        drop(file);
        let out = xpx(
            &dir,
            &["--no-config", "--fix", "--unsafe-fixes", "nb.ipynb"],
        );
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(fs::read_to_string(&path).expect("read"), input);
        assert_eq!(
            path.metadata()
                .expect("metadata")
                .modified()
                .expect("mtime"),
            std::time::SystemTime::UNIX_EPOCH
        );
        assert_eq!(stdout_text(&xpx_stdin(&["--fix"], &input)), input);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn multi_pass_renames_keep_cell_starts_and_later_edits_aligned() {
    let input = notebook(
        vec![
            code("import typing as typing"),
            markdown("# heading"),
            code("from pkg import Alpha as a, Beta as b\nx = a() + b()"),
            code("import os as os\n"),
            code("print('é')"),
        ],
        json!({}),
    );
    let out = xpx_stdin(
        &[
            "--select",
            "python/import-alias",
            "--fix",
            "--unsafe-fixes",
            "--show-fixes",
        ],
        &input,
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Fixed 4 issue(s)"));
    let cells = &stdout_json(&out)["cells"];
    assert_eq!(cells[0]["source"], json!(["import typing"]));
    assert_eq!(
        cells[2]["source"],
        json!(["from pkg import Alpha, Beta\n", "x = Alpha() + Beta()"])
    );
    assert_eq!(cells[3]["source"], json!(["import os\n"]));
    assert_eq!(cells[4]["source"], json!(["print('é')"]));
}

#[test]
fn ipython_commands_withhold_import_renames_across_the_notebook() {
    let local = |command| {
        code(&format!(
            "def calculate():\n    import math as maths\n    {command}\n    return maths.pi"
        ))
    };
    for (rule, cells) in [
        ("python/import-alias", vec![local("%time maths.sqrt(4)")]),
        ("python/import-alias", vec![local("!echo {maths}")]),
        ("python/import-alias", vec![local("output = !echo {maths}")]),
        (
            "python/import-alias",
            vec![code("import math as maths"), code("%time maths.sqrt(4)")],
        ),
        (
            "numpy/numpy-import-alias",
            vec![code("import numpy as num"), code("!echo {num}")],
        ),
    ] {
        let input = notebook(cells, json!({}));
        let select = ["--select", rule];
        let check = xpx_stdin(&[&select[..], &["--format", "json"]].concat(), &input);
        let items = stdout_json(&check);
        assert_eq!(items[0]["rule"], rule, "{items}");
        assert_eq!(items[0]["fixable"], false, "{items}");
        assert!(items[0].get("fix").is_none());
        let safe = xpx_stdin(&[&select[..], &["--fix"]].concat(), &input);
        assert_eq!(safe.status.code(), Some(1), "{safe:?}");
        assert_eq!(stdout_text(&safe), input);
        for flag in ["--fix", "--diff"] {
            let out = xpx_stdin(&[&select[..], &[flag, "--unsafe-fixes"]].concat(), &input);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert_eq!(stdout_text(&out), if flag == "--fix" { &input } else { "" });
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("IPython escape"),
                "{out:?}"
            );
        }
    }
}

#[test]
fn remaining_diagnostic_uses_the_cell_id_written_by_ruff() {
    let dir = temp_dir("generated-id");
    let path = dir.join("nb.ipynb");
    let input = notebook(
        vec![code("import os as os\nimport math as maths")],
        json!({}),
    );
    fs::write(&path, input).expect("fixture");
    let out = xpx(
        &dir,
        &[
            "--no-config",
            "--select",
            "python/import-alias",
            "--fix",
            "--format",
            "json",
            "nb.ipynb",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let fixed: Value =
        serde_json::from_slice(&fs::read(path).expect("fixed notebook")).expect("JSON");
    let id = &fixed["cells"][0]["id"];
    assert!(id.is_string());
    assert_eq!(stdout_json(&out)[0]["cell_id"], *id);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cross_cell_alias_edits_are_rejected_as_a_unit() {
    let input = notebook(
        vec![
            code("x = 1\ny = 2"),
            markdown("# imports"),
            code_with_id("alias", "%time x\nfrom pkg import Alpha as a"),
            code("z = a()"),
        ],
        json!({}),
    );
    let args = ["--select", "python/import-alias", "--unsafe-fixes"];
    let out = xpx_stdin(&[&args[..], &["--fix"]].concat(), &input);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(stdout_text(&out), input);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("warning: in.ipynb:cell 3:2: [python/import-alias]")
    );
    let diff = xpx_stdin(&[&args[..], &["--diff"]].concat(), &input);
    assert_eq!(diff.status.code(), Some(1));
    assert_eq!(diff.stdout, b"");
    let items = stdout_json(&xpx_stdin(
        &["--select", "python/import-alias", "--format", "json"],
        &input,
    ));
    assert_eq!(items[0]["fixable"], false);
    assert!(items[0].get("fix").is_none());
}

#[test]
fn full_line_deletion_must_leave_the_synthetic_separator_intact() {
    // Deleting an alias statement includes its newline. Only a newline stored in
    // the cell may be removed, even in the final cell of a notebook.
    let flags = ["--select", "python/symbol-alias", "--fix", "--unsafe-fixes"];
    for trailing_cell in [false, true] {
        let input = |line| {
            let mut cells = vec![code("import os"), code(line)];
            if trailing_cell {
                cells.push(code("pass"));
            }
            notebook(cells, json!({}))
        };
        let original = input("other = os");
        let skipped = xpx_stdin(&flags, &original);
        assert_eq!(skipped.status.code(), Some(1), "{skipped:?}");
        assert_eq!(stdout_text(&skipped), original);
        assert!(String::from_utf8_lossy(&skipped.stderr).contains("outside a single code cell"));
        let accepted = xpx_stdin(&flags, &input("other = os\n"));
        assert_eq!(accepted.status.code(), Some(0), "{accepted:?}");
        let fixed = stdout_json(&accepted);
        assert_eq!(fixed["cells"][1]["source"], json!([]));
        if trailing_cell {
            assert_eq!(fixed["cells"][2]["source"], json!(["pass"]));
        }
    }
}

#[test]
fn insertion_at_cell_start_belongs_to_the_following_cell() {
    let input = notebook(
        vec![
            code("import scipy as sp"),
            code("x = sp.array([1])"),
            code("y = 1"),
        ],
        json!({}),
    );
    let items = stdout_json(&xpx_stdin(
        &["--select", "scipy/removed-in-scipy", "--format", "json"],
        &input,
    ));
    let edits = &items[0]["fix"]["edits"];
    assert_eq!(items[0]["cell"], 2);
    assert_eq!(edits[0]["start"], 0);
    assert_eq!(edits[0]["end"], 0);
    assert_eq!(edits[0]["location"], json!({"line":1, "column":1}));
    assert_eq!(edits[1]["start"], 4);
    let out = xpx_stdin(&["--select", "scipy/removed-in-scipy", "--fix"], &input);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let cells = &stdout_json(&out)["cells"];
    assert_eq!(cells[0]["source"], json!(["import scipy as sp"]));
    assert_eq!(
        cells[1]["source"],
        json!(["import numpy as np\n", "x = np.array([1])"])
    );
    assert_eq!(cells[2]["source"], json!(["y = 1"]));
}

#[test]
fn import_insertions_cannot_displace_leading_cell_magics() {
    for cells in [
        vec![code("%%time\nimport scipy as sp\nx = sp.array([1])")],
        vec![
            code("import scipy as sp"),
            code("%%time\nx = sp.array([1])"),
        ],
        vec![
            code("import scipy as sp"),
            code("\r\n%%capture result\r\nx = sp.array([1])"),
        ],
    ] {
        let input = notebook(cells, json!({}));
        let select = ["--select", "scipy/removed-in-scipy"];
        let check = xpx_stdin(&[&select[..], &["--format", "json"]].concat(), &input);
        let items = stdout_json(&check);
        assert_eq!(items[0]["fixable"], false, "{items}");
        assert!(items[0].get("fix").is_none());
        for flag in ["--fix", "--diff"] {
            let out = xpx_stdin(&[&select[..], &[flag]].concat(), &input);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert_eq!(stdout_text(&out), if flag == "--fix" { &input } else { "" });
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("leading cell magic"),
                "{out:?}"
            );
        }
    }
}

#[test]
fn metadata_loss_rolls_back_before_disk_stdin_or_diff_output() {
    let dir = temp_dir("metadata");
    let path = dir.join("nb.ipynb");
    let mut cell = code_with_id("keep", "x = 1");
    cell["metadata"] = json!({"vscode":{"languageId":"python", "custom":42}});
    // Ruff drops the custom property even when it only edits a different cell.
    let input = notebook(vec![cell, code("import typing as typing")], json!({}));
    fs::write(&path, &input).expect("write fixture");
    let flags = ["--select", "python/import-alias"];
    let result = xpx(
        &dir,
        &[
            &flags[..],
            &["--no-config", "--fix", "--format", "json", "nb.ipynb"],
        ]
        .concat(),
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(fs::read_to_string(&path).expect("read"), input);
    let items = stdout_json(&result);
    assert_eq!(items[0]["kind"], "fix-warning");
    assert!(
        items[0]["message"]
            .as_str()
            .is_some_and(|s| s.contains("metadata"))
    );
    assert_eq!(items[1]["fixable"], false);
    for flag in ["--fix", "--diff"] {
        let out = xpx_stdin(&[&flags[..], &[flag]].concat(), &input);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(stdout_text(&out), if flag == "--fix" { &input } else { "" });
        assert!(String::from_utf8_lossy(&out.stderr).contains("metadata"));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_object_keys_roll_back_even_when_nested_or_escaped() {
    let dir = temp_dir("duplicate-keys");
    let path = dir.join("nb.ipynb");
    let template = notebook(
        vec![code("import typing as typing")],
        json!({"placeholder":true}),
    );
    for metadata in [r#"{"a":1,"a":2}"#, r#"{"nested":[{"a":1,"\u0061":2}]}"#] {
        let input = template.replace(r#"{"placeholder":true}"#, metadata);
        fs::write(&path, &input).expect("fixture");
        let out = xpx(
            &dir,
            &[
                "--no-config",
                "--select",
                "python/import-alias",
                "--fix",
                "--format",
                "json",
                "nb.ipynb",
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let items = stdout_json(&out);
        assert_eq!(items[0]["kind"], "fix-warning");
        assert_eq!(items[1]["fixable"], false);
        assert_eq!(fs::read_to_string(&path).expect("read"), input);
        let stdin = xpx_stdin(&["--fix", "--select", "python/import-alias"], &input);
        assert_eq!(stdin.status.code(), Some(1));
        assert_eq!(stdout_text(&stdin), input);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn array_root_notebook_rolls_back_without_panicking() {
    // Serde accepts a sequence of struct fields, but a rewrite would change its JSON shape.
    let input = r#"[[{"cell_type":"code","execution_count":null,"metadata":{},"outputs":[],"source":"import typing as typing"}],{},4,4]"#;
    let out = xpx_stdin(&["--select", "python/import-alias", "--fix"], input);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(stdout_text(&out), input);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("warning: in.ipynb: skipped notebook autofixes")
    );
}

#[test]
fn notebook_numbers_retain_decimal_precision_across_other_cell_fixes() {
    let numbers = "[0.9583275921953511,100.35162255136137,1e2,100.0,0.0,-0.0,1.00000000000000000001,18446744073709551615,-9223372036854775808]";
    let mut output = code("text = '100000000000000000001'");
    output["outputs"] =
        json!([{"output_type":"display_data","data":{"application/json":"numbers"},"metadata":{}}]);
    let input = notebook(
        vec![output, code("import typing as typing")],
        json!({"values":"numbers"}),
    )
    .replace("\"numbers\"", numbers);
    let out = xpx_stdin(&["--select", "python/import-alias", "--fix"], &input);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let fixed = stdout_json(&out);
    let expected: Value = serde_json::from_str(numbers).expect("numbers");
    assert_eq!(
        fixed["cells"][0]["outputs"][0]["data"]["application/json"],
        expected
    );
    assert_eq!(fixed["metadata"]["values"], expected);
    assert_eq!(fixed["cells"][1]["source"], json!(["import typing"]));
    for raw in [
        "0.9583275921953511",
        "100.35162255136137",
        "1.00000000000000000001",
    ] {
        assert_eq!(stdout_text(&out).matches(raw).count(), 2);
    }
}

#[test]
fn ambiguous_numeric_data_leaves_notebooks_byte_identical() {
    let dir = temp_dir("numbers");
    let path = dir.join("nb.ipynb");
    let mut output = code("x = 1");
    output["outputs"] = json!([{"output_type":"display_data","data":{"application/json":"output-value"},"metadata":{}}]);
    let template = notebook(
        vec![output, code("import typing as typing")],
        json!({"x":"metadata-value"}),
    );
    for input in [
        template.replace("\"metadata-value\"", "100000000000000000001"),
        template.replace("\"output-value\"", "-100000000000000000001"),
        template.replace(
            "\"metadata-value\"",
            r#"{"$serde_json::private::Number":"42"}"#,
        ),
        template.replace(
            "\"output-value\"",
            r#"{"\u0024serde_json::private::Number":"42"}"#,
        ),
    ] {
        fs::write(&path, &input).expect("write fixture");
        let out = xpx(
            &dir,
            &[
                "--no-config",
                "--select",
                "python/import-alias",
                "--fix",
                "--format",
                "json",
                "nb.ipynb",
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(stdout_json(&out)[0]["kind"], "fix-warning");
        assert_eq!(fs::read_to_string(&path).expect("read"), input);
        let stdin = xpx_stdin(&["--fix", "--select", "python/import-alias"], &input);
        assert_eq!(stdin.status.code(), Some(1));
        assert_eq!(stdout_text(&stdin), input);
    }
    let _ = fs::remove_dir_all(&dir);
}

fn write_reference_project(dir: &Path) {
    fs::write(dir.join("xpx.toml"), r#"
select = ["python/citation-outside-references","python/source-derived-name","numpy/removed-in-numpy-2","python/import-alias"]
[references]
citation-paths = ["refs.py"]
surname-reference-paths = ["refs.py"]
name-paths = ["nb.ipynb"]
"#).expect("config");
    fs::write(dir.join("refs.py"), "\"\"\"Uses Smith (2020).\"\"\"\n").expect("refs");
}

#[test]
fn refreshed_references_keep_rejected_notebook_fixes_and_cell_locations() {
    let dir = temp_dir("refresh");
    write_reference_project(&dir);
    let input = notebook(
        vec![
            code("import numpy as np\nsmith_rate = 1"),
            markdown("# pattern"),
            code_with_id("pattern", "%time x\nmatch x:\n    case np.PZERO(): pass"),
        ],
        json!({}),
    );
    fs::write(dir.join("nb.ipynb"), &input).expect("notebook");
    let out = xpx(&dir, &["--unsafe-fixes", "--fix", "--format", "json", "."]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let items = stdout_json(&out);
    assert_eq!(items[0]["kind"], "fix-warning");
    assert_eq!(items[1]["rule"], "python/source-derived-name", "{items}");
    assert_eq!(items[2]["rule"], "numpy/removed-in-numpy-2");
    for item in [&items[0], &items[2]] {
        assert_eq!(item["cell"], 3);
        assert_eq!(item["cell_id"], "pattern");
        assert_eq!(item["line"], 3);
        assert_eq!(item["fixable"], false);
        assert!(item.get("fix").is_none());
    }
    assert_eq!(
        fs::read_to_string(dir.join("nb.ipynb")).expect("read"),
        input
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reference_refresh_distinguishes_alias_fixes_on_the_same_statement() {
    let dir = temp_dir("refresh-aliases");
    write_reference_project(&dir);
    // Only the first alias contains a comment. A separate invalid edit in the
    // pattern cell rolls the notebook back before the reference refresh.
    let input = notebook(
        vec![
            code("from pkg import (Alpha  # preserve\n    as Alpha, Alpha as Alpha)"),
            code("import numpy as np\nsmith_rate = 1"),
            code("match x:\n    case np.PZERO(): pass"),
        ],
        json!({}),
    );
    fs::write(dir.join("nb.ipynb"), &input).expect("notebook");
    let out = xpx(&dir, &["--unsafe-fixes", "--fix", "--format", "json", "."]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let items = stdout_json(&out);
    assert_eq!(items[0]["kind"], "fix-warning");
    assert_eq!(items[3]["rule"], "python/source-derived-name", "{items}");
    let (first, second) = (&items[1], &items[2]);
    assert_eq!(first["rule"], "python/import-alias");
    assert_eq!(first["rule"], second["rule"]);
    assert_eq!(first["message"], second["message"]);
    assert_eq!(first["start"], second["start"]);
    assert_eq!(first["end"], second["end"]);
    assert_eq!(first["fixable"], false);
    assert_eq!(second["fix"]["applicability"], "safe");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn atomic_writes_preserve_symlinks_and_permissions_and_refuse_read_only_files() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let dir = temp_dir("atomic");
    let targets = dir.join("targets");
    fs::create_dir(&targets).expect("dir");
    for (name, input) in [
        (
            "nb.ipynb",
            notebook(vec![code("import typing as typing")], json!({})),
        ),
        ("script.py", "import typing as typing\n".to_string()),
    ] {
        let path = targets.join(name);
        let link = dir.join(name);
        symlink(Path::new("targets").join(name), &link).expect("link");
        fs::write(&path, &input).expect("write");
        let fix = || {
            xpx(
                &dir,
                &[
                    "--no-config",
                    "--fix",
                    "--select",
                    "python/import-alias",
                    name,
                ],
            )
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).expect("read only");
        let original = fs::metadata(&path).expect("metadata");
        assert_eq!(fix().status.code(), Some(2));
        assert_eq!(fs::read_to_string(&path).expect("read"), input);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).expect("writable");
        let out = fix();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(link.is_symlink());
        let updated = fs::metadata(&path).expect("metadata");
        assert_ne!(original.ino(), updated.ino());
        assert_eq!(updated.mode() & 0o777, 0o750);
        assert!(
            !fs::read_to_string(&path)
                .expect("read")
                .contains("as typing")
        );
    }
    assert_eq!(fs::read_dir(&targets).expect("targets").count(), 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rollback_clears_only_eligible_fixes_in_the_failing_cell() {
    let dir = temp_dir("eligibility");
    let input = notebook(
        vec![
            code("import numpy as np"),
            code("from pkg import Alpha as a\nmatch x:\n    case np.PZERO(): pass\nz = a()"),
        ],
        json!({}),
    );
    fs::write(dir.join("nb.ipynb"), &input).expect("write fixture");
    let run = |extra: &[&str]| {
        let args = [
            "--no-config",
            "--select",
            "numpy/removed-in-numpy-2,python/import-alias",
            "--format",
            "json",
            "--fix",
            "nb.ipynb",
        ];
        let out = xpx(&dir, &[&args[..], extra].concat());
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        stdout_json(&out)
    };
    let safe = run(&[]);
    assert_eq!(safe[0]["rule"], "numpy/removed-in-numpy-2");
    assert_eq!(safe[0]["line"], 3);
    assert_eq!(safe[1]["fix"]["applicability"], "unsafe");
    assert_eq!(safe[2]["fixable"], false);
    assert!(safe[2].get("fix").is_none());

    let both = run(&["--unsafe-fixes"]);
    assert_eq!(both[0]["kind"], "fix-warning");
    assert_eq!(both[0]["cell"], 2);
    assert!(both[0].get("rule").is_none(), "{both}");
    for diagnostic in [&both[1], &both[2]] {
        assert_eq!(diagnostic["fixable"], false);
        assert!(diagnostic.get("fix").is_none());
    }
    assert_eq!(
        fs::read_to_string(dir.join("nb.ipynb")).expect("read"),
        input
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn invalid_ipython_after_edit_rolls_back_the_whole_notebook() {
    let dir = temp_dir("rollback");
    let path = dir.join("nb.ipynb");
    // Replacing np.PZERO with 0.0 would make the class pattern invalid.
    let input = notebook(
        vec![
            code("import numpy as np\nvalid = np.PZERO"),
            markdown("# matching"),
            code_with_id("match", "%time x\nmatch x:\n    case np.PZERO(): pass"),
        ],
        json!({}),
    );
    fs::write(&path, &input).expect("write");
    let run = |format| {
        xpx(
            &dir,
            &[
                "--no-config",
                "--select",
                "numpy/removed-in-numpy-2",
                "--fix",
                "--format",
                format,
                "nb.ipynb",
            ],
        )
    };
    let out = run("json");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let items = stdout_json(&out);
    assert_eq!(items[0]["kind"], "fix-warning");
    assert_eq!(items[0]["cell"], 3);
    assert_eq!(items[0]["cell_id"], "match");
    assert_eq!(items[0]["line"], 3);
    assert_eq!(items[1]["cell"], 1);
    let github = stdout_text(&run("github"));
    assert!(
        github.starts_with("::warning file=") && github.contains("nb.ipynb,title="),
        "{github}"
    );
    assert!(
        github.contains("::nb.ipynb:cell 3:3: [numpy/removed-in-numpy-2]"),
        "{github}"
    );
    let sarif = stdout_json(&run("sarif"));
    let props = &sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0]["locations"]
        [0]["properties"];
    assert_eq!(props["cell"], 3);
    assert_eq!(props["startLine"], 3);
    assert!(props.get("startColumn").is_none(), "{props}");
    assert_eq!(fs::read_to_string(&path).expect("read"), input);
    for flag in ["--fix", "--diff"] {
        let out = xpx_stdin(&[flag, "--select", "numpy/removed-in-numpy-2"], &input);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(stdout_text(&out), if flag == "--fix" { &input } else { "" });
        assert!(String::from_utf8_lossy(&out.stderr).contains("produced invalid IPython"));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn directory_fixes_scripts_and_notebooks_but_skips_invalid_inputs() {
    let dir = temp_dir("mixed");
    let good = notebook(vec![code("import typing as typing")], json!({}));
    let broken = notebook(
        vec![code("import typing as typing"), code("def broken(:")],
        json!({}),
    );
    let script = dir.join("script.py");
    fs::write(&script, "import typing as typing\n").expect("script");
    fs::write(dir.join("ok.IPYNB"), &good).expect("notebook");
    fs::write(dir.join("broken.ipynb"), &broken).expect("broken");
    let out = xpx(
        &dir,
        &[
            "--no-config",
            "--select",
            "python/import-alias",
            "--fix",
            ".",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        fs::read_to_string(script).expect("script"),
        "import typing\n"
    );
    assert!(
        fs::read_to_string(dir.join("ok.IPYNB"))
            .expect("read")
            .contains("\"import typing\"")
    );
    assert_eq!(
        fs::read_to_string(dir.join("broken.ipynb")).expect("read"),
        broken
    );
    assert_eq!(stdout_text(&xpx_stdin(&["--fix"], &broken)), broken);
    for bad in [
        good.replace("\"nbformat\":4", "\"nbformat\":5"),
        "invalid".to_owned(),
    ] {
        fs::write(dir.join("bad.ipynb"), &bad).expect("write");
        for flag in ["--fix", "--diff"] {
            let out = xpx(&dir, &["--no-config", flag, "bad.ipynb"]);
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert_eq!(out.stdout, b"");
            assert_eq!(
                fs::read_to_string(dir.join("bad.ipynb")).expect("read"),
                bad
            );
            let stdin = xpx_stdin(&[flag], &bad);
            assert_eq!(stdin.status.code(), Some(2));
            assert_eq!(stdin.stdout, b"");
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn notebook_spelling_wins_over_symlink_for_per_file_ignores() {
    let dir = temp_dir("symlink-ignore");
    let input = notebook(vec![code("import typing as typing")], json!({}));
    let path = dir.join("real.ipynb");
    fs::write(&path, &input).expect("fixture");
    std::os::unix::fs::symlink("real.ipynb", dir.join("alias.py")).expect("link");
    fs::write(
        dir.join("xpx.toml"),
        r#"
select = ["python/import-alias"]
[per-file-ignores]
"*.ipynb" = ["python/import-alias"]
"#,
    )
    .expect("config");
    for (first, second) in [("alias.py", "real.ipynb"), ("real.ipynb", "alias.py")] {
        let out = xpx(&dir, &["--fix", first, second]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(fs::read_to_string(&path).expect("read"), input);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn symlink_aliases_are_checked_once_as_notebooks_in_either_order() {
    let dir = temp_dir("symlinks");
    let input = notebook(vec![code("import typing as typing")], json!({}));
    for (name, link) in [("real.ipynb", "alias.py"), ("storage", "view.ipynb")] {
        let path = dir.join(name);
        let alias = dir.join(link);
        std::os::unix::fs::symlink(&path, &alias).expect("link");
        for paths in [&[link][..], &[name, link], &[link, name]] {
            fs::write(&path, &input).expect("write");
            let out = xpx(
                &dir,
                &[
                    &[
                        "--no-config",
                        "--select",
                        "python/import-alias",
                        "--fix",
                        "--show-fixes",
                    ],
                    paths,
                ]
                .concat(),
            );
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("Fixed 1 issue(s)"));
            assert!(alias.is_symlink());
            assert!(
                fs::read_to_string(&path)
                    .expect("read")
                    .contains("\"import typing\"")
            );
            fs::write(&path, "import typing as typing\n").expect("write");
            let bad = xpx(&dir, &[&["--no-config", "--fix"], paths].concat());
            assert_eq!(bad.status.code(), Some(2), "{bad:?}");
            assert_eq!(
                fs::read_to_string(&path).expect("read"),
                "import typing as typing\n"
            );
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn directory_scans_apply_excludes_and_per_file_ignores_to_notebooks() {
    let dir = temp_dir("discovery");
    let write = |rel: &str| {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(path, cross_cell_notebook()).expect("write notebook");
    };
    for rel in [
        "found.ipynb",
        "UPPER.IPYNB",
        "gitignored.ipynb",
        "excluded/nb.ipynb",
        "allowed/nb.ipynb",
        ".ipynb_checkpoints/found-checkpoint.ipynb",
    ] {
        write(rel);
    }
    fs::create_dir_all(dir.join(".git")).expect("create .git");
    fs::write(dir.join(".gitignore"), "gitignored.ipynb\n").expect("write .gitignore");
    fs::write(
        dir.join("xpx.toml"),
        "select = [\"pandas/apply-pd-series\"]\nextend-exclude = [\"excluded/**\"]\n\
         [per-file-ignores]\n\"allowed/*.ipynb\" = [\"pandas/apply-pd-series\"]\n",
    )
    .expect("write config");

    let items = stdout_json(&xpx(&dir, &["--format", "json", "."]));
    let paths: Vec<_> = items
        .as_array()
        .expect("array")
        .iter()
        .map(|item| item["path"].as_str().expect("path"))
        .collect();
    assert_eq!(paths, ["./UPPER.IPYNB", "./found.ipynb"]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn suppressions_name_cell_lines_and_import_side_effects_are_exempt() {
    let nb = notebook(
        vec![
            code("import pandas as pd\n\ndef load_frame():\n    return pd.DataFrame()"),
            code("print(load_frame())\ny = 1  # xpx: ignore[pandas/apply-pd-series]"),
        ],
        json!({}),
    );
    let items = stdout_json(&xpx_stdin(&["--format", "json"], &nb));
    assert_eq!(items.as_array().map(Vec::len), Some(1), "{items}");
    assert_eq!(items[0]["rule"], "xpx/unused-suppression");
    assert_eq!(
        (&items[0]["cell"], &items[0]["line"]),
        (&json!(2), &json!(2))
    );
    assert!(
        items[0]["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("suppression on line 2."))
    );
}

#[cfg(feature = "typed")]
#[test]
fn typed_diagonal_preview_and_safe_fix_use_only_the_product_cell() {
    let dir = temp_dir("diagonal");
    let path = dir.join("nb.ipynb");
    let input = notebook(
        vec![
            code_with_id("setup", "import numpy as np\na = np.eye(3)\nv = np.ones(3)"),
            json!({"id":"note", "cell_type":"markdown", "metadata":{}, "source":"a @ np.diag(v)"}),
            code_with_id("product", "result = a @ np.diag(v)"),
        ],
        json!({"language_info": {"name": "python"}}),
    );
    fs::write(&path, &input).expect("write fixture");
    let run = |extra: &[&str]| {
        xpx(
            &dir,
            &[&["--select", "numpy/matmul-diagonal", "nb.ipynb"], extra].concat(),
        )
    };
    let report = stdout_json(&run(&["--format", "json"]));
    assert_eq!(report[0]["rule"], "numpy/matmul-diagonal");
    assert_eq!(report[0]["cell"], 3);
    assert_eq!(report[0]["cell_id"], "product");
    let operands = report[0]["evidence"].as_array().expect("operand evidence");
    assert_eq!(operands.len(), 2);
    for (proof, column) in operands.iter().zip([10, 22]) {
        assert_eq!(proof["cell"], 3);
        assert_eq!(proof["cell_id"], "product");
        assert_eq!(proof["location"], json!({"line": 1, "column": column}));
    }
    let diff = run(&["--diff"]);
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    assert!(stdout_text(&diff).contains("result = a * v"), "{diff:?}");
    assert_eq!(fs::read_to_string(&path).expect("unchanged"), input);
    let fix = run(&["--fix"]);
    assert_eq!(fix.status.code(), Some(0), "{fix:?}");
    let mut expected: Value = serde_json::from_str(&input).expect("input");
    expected["cells"][2]["source"] = json!(["result = a * v"]);
    let fixed: Value = serde_json::from_slice(&fs::read(&path).expect("fixed")).expect("JSON");
    assert_eq!(fixed, expected);
    assert_eq!(run(&["--diff"]).status.code(), Some(0));
    fs::remove_dir_all(dir).expect("cleanup");
}
