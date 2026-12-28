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
    assert_eq!(item["fixable"], false);
    assert!(item.get("fix").is_none());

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
fn fix_and_diff_refuse_notebooks_and_never_write_them() {
    let dir = temp_dir("read-only");
    let bytes = cross_cell_notebook();
    let nb = dir.join("nb.ipynb");
    let script = dir.join("script.py");
    fs::write(&nb, &bytes).expect("write notebook");
    fs::write(&script, "import typing as typing\n").expect("write script");

    for flags in [
        &["--diff", "--unsafe-fixes", "nb.ipynb"][..],
        &["--fix", "--unsafe-fixes", "nb.ipynb"],
        &["--fix", "--unsafe-fixes", "."],
    ] {
        let out = xpx(&dir, &[&["--no-config"], flags].concat());
        assert_eq!(out.status.code(), Some(2), "{flags:?}: {out:?}");
        assert_eq!(out.stdout, b"");
        assert!(String::from_utf8_lossy(&out.stderr).contains("autofix is not supported"));
        assert_eq!(fs::read_to_string(&nb).expect("read notebook"), bytes);
    }
    // The directory run still fixed the script next to the notebook.
    assert_eq!(
        fs::read_to_string(&script).expect("read script"),
        "import typing\n"
    );

    for flag in ["--fix", "--diff"] {
        let out = xpx_stdin(&[flag, "--unsafe-fixes"], &bytes);
        assert_eq!(out.status.code(), Some(2), "{flag}: {out:?}");
        assert_eq!(out.stdout, b"");
    }

    // Links reach the same protection. A file that is also passed under a non-notebook name stays
    // untouched too, even if its content is Python source that `--fix` would change.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&nb, dir.join("alias.py")).expect("create link");
        let storage = dir.join("storage");
        let fixable = "import typing as typing\n".to_string();
        fs::write(&storage, &fixable).expect("write storage");
        std::os::unix::fs::symlink(&storage, dir.join("view.ipynb")).expect("create link");
        for (paths, target, content) in [
            (&["alias.py"][..], &nb, &bytes),
            (&["storage", "view.ipynb"], &storage, &fixable),
            (&["view.ipynb", "storage"], &storage, &fixable),
        ] {
            let flags = ["--no-config", "--fix", "--unsafe-fixes"];
            let out = xpx(&dir, &[&flags, paths].concat());
            assert_eq!(out.status.code(), Some(2), "{paths:?}: {out:?}");
            assert_eq!(&fs::read_to_string(target).expect("read target"), content);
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
