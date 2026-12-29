use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{Value, json};

const RULE: &str = "pandas/apply-pd-series";
const BAD: &str = "df['pair'].apply(pd.Series)\n";
const IMPORT: &str = "import pandas as pd\n";

struct Project(PathBuf);

impl Project {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("xpx-baseline-{}-{label}", std::process::id()));
        fs::create_dir(&path).expect("create project");
        Self(path)
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("project")).expect("subdirectory");
        fs::write(path, content).expect("write fixture");
    }

    fn git(&self, args: &[&str]) {
        let result = Command::new("git")
            .current_dir(&self.0)
            .args([
                "-c",
                "user.name=xpx",
                "-c",
                "user.email=xpx@example.org",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .expect("git");
        assert!(result.status.success(), "{result:?}");
    }

    fn commit(&self) {
        self.git(&["init", "-q"]);
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "base"]);
    }

    fn run(&self, args: &[&str], code: i32) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_xpx"))
            .current_dir(&self.0)
            .args(["check", "-j", "2"])
            .args(args)
            .output()
            .expect("run xpx");
        assert_eq!(output.status.code(), Some(code), "{args:?} {output:?}");
        output
    }

    fn json(&self, args: &[&str], code: i32) -> Value {
        self.json_for(RULE, args, code)
    }

    fn json_for(&self, rule: &str, args: &[&str], code: i32) -> Value {
        let output = self.run(
            &[&["--format", "json", "--select", rule][..], args].concat(),
            code,
        );
        assert!(output.stderr.is_empty(), "{output:?}");
        serde_json::from_slice(&output.stdout).expect("JSON")
    }

    fn since(&self, paths: &[&str], new: usize, unchanged: usize, resolved: usize) {
        let report = self.json(
            &[&["--since", "HEAD"][..], paths].concat(),
            i32::from(new > 0),
        );
        assert_eq!(
            report["summary"],
            json!({"new":new,"unchanged":unchanged,"resolved":resolved})
        );
        assert_eq!(
            report["diagnostics"].as_array().expect("diagnostics").len(),
            new
        );
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn portable_snapshots_survive_line_shifts_and_function_reordering() {
    let a = Project::new("original");
    let b = Project::new("copy");
    let method =
        format!("class C:\n    async def run(self):\n        def inner():\n            {BAD}");
    let other = "def other():\n    pass\n";
    a.write("src/mod.py", &format!("{IMPORT}{method}{other}"));
    let plain = a.json(&[], 1);
    assert!(plain.is_array());
    assert_eq!(a.json(&["--write-baseline", "debt.json"], 0), plain);
    let bytes = fs::read(a.0.join("debt.json")).expect("read baseline");
    let stored: Value = serde_json::from_slice(&bytes).expect("snapshot");
    assert_eq!(stored["entries"][0]["fingerprint"]["path"], "src/mod.py");
    assert_eq!(
        stored["entries"][0]["fingerprint"]["qualname"],
        "C.run.inner"
    );
    b.write(
        "src/mod.py",
        &format!("{IMPORT}{other}{}{method}", "\n".repeat(20)),
    );
    b.json(&["--write-baseline", "debt.json"], 0);
    assert_eq!(bytes, fs::read(b.0.join("debt.json")).expect("moved"));
    assert_eq!(
        b.json(&["--baseline", "debt.json"], 0)["summary"]["unchanged"],
        1
    );
    b.write(
        "src/mod.py",
        &format!("{IMPORT}{}", method.replace("class C", "class D")),
    );
    assert_eq!(
        b.json(&["--baseline", "debt.json"], 1)["summary"],
        json!({"new":1,"unchanged":0,"resolved":1})
    );
}

#[test]
fn duplicates_do_not_cancel_a_fix_in_another_scope() {
    for old in [1, 2] {
        let p = Project::new(&format!("dup-{old}"));
        let function = |n| format!("{IMPORT}def f():\n{}", format!("    {BAD}").repeat(n));
        p.write("a.py", &format!("{}def g():\n    {BAD}", function(old)));
        p.commit();
        p.json(&["--write-baseline", "base.json"], 0);
        p.write("a.py", &function(old + 1));
        p.since(&[], 1, old, 1);
        let report = p.json(&["--baseline", "base.json"], 1);
        assert_eq!(
            report["summary"],
            json!({"new":1,"unchanged":old,"resolved":1})
        );
        assert_eq!(report["diagnostics"][0]["line"], old + 3);
        if old == 1 {
            continue;
        }
        assert_eq!(
            p.json(
                &[
                    "--baseline",
                    "base.json",
                    "--statistics",
                    "--fail-on",
                    "error"
                ],
                0
            )["statistics"][0]["count"],
            1
        );
        p.json(&["--since", "HEAD", "--exit-zero"], 0);
        assert_eq!(
            p.json(&["--baseline", "base.json", "--min-severity", "error"], 0)["summary"]["resolved"],
            0
        );
    }
}

#[test]
fn an_existing_warning_cannot_hide_a_new_error_at_the_same_snippet() {
    let p = Project::new("severity");
    let imports = "from sklearn.metrics import roc_auc_score, log_loss\n";
    let warning = "pred = clf.predict(X)\nroc_auc_score(y, pred)\n";
    let error = "pred = clf.predict(X)\nlog_loss(y, pred)\n";
    p.write("a.py", &format!("{imports}{warning}"));
    p.commit();
    p.write("xpx.toml", "[rules]\n'sklearn/auc-from-labels' = 'hint'\n");
    let saved = p.run(&["--write-baseline", "base.json", "--format", "json"], 0);
    let output: Value = serde_json::from_slice(&saved.stdout).expect("JSON");
    assert_eq!(output[0]["severity"], "hint");
    fs::remove_file(p.0.join("xpx.toml")).expect("remove override");
    p.write("a.py", &format!("{imports}{error}{warning}"));
    for [flag, value] in [["--baseline", "base.json"], ["--since", "HEAD"]] {
        for threshold in ["--fail-on", "--min-severity"] {
            let out = p.run(
                &[
                    flag,
                    value,
                    "--select",
                    "sklearn/auc-from-labels",
                    "--format",
                    "json",
                    threshold,
                    "error",
                ],
                1,
            );
            let report: Value = serde_json::from_slice(&out.stdout).expect("JSON");
            assert_eq!(report["diagnostics"][0]["severity"], "error");
            let unchanged = usize::from(threshold == "--fail-on");
            assert_eq!(
                report["summary"],
                json!({"new":1,"unchanged":unchanged,"resolved":0})
            );
        }
    }
}

#[test]
fn stale_warnings_are_read_only_in_all_formats() {
    let p = Project::new("prune");
    p.write("a.py", &format!("{IMPORT}{BAD}"));
    p.json(&["--write-baseline", "base.json"], 0);
    let before = fs::read(p.0.join("base.json")).expect("baseline");
    let args = ["--baseline", "base.json", "--prune-baseline"];
    p.write("a.py", "def broken(:");
    assert_eq!(
        p.json(&args, 1)["summary"],
        json!({"new":0,"unchanged":0,"resolved":0})
    );
    p.write("a.py", "");
    let result = p.json(&args, 0);
    assert_eq!(result["diagnostics"], json!([]));
    assert!(
        result["summary"]["warning"]
            .as_str()
            .expect("warning")
            .contains("stale")
    );
    for format in ["pretty", "concise", "github", "sarif"] {
        let output = p.run(&[&args[..], &["--format", format]].concat(), 0);
        if format == "sarif" {
            let sarif: Value = serde_json::from_slice(&output.stdout).expect("sarif");
            assert_eq!(sarif["runs"][0]["properties"]["resolved"], 1);
            assert_eq!(sarif["runs"][0]["results"], json!([]));
        }
        let text = String::from_utf8([output.stdout, output.stderr].concat()).expect("utf8");
        assert!(text.contains("stale"), "{format}");
    }
    assert_eq!(
        before,
        fs::read(p.0.join("base.json")).expect("unchanged baseline")
    );
}

#[test]
fn errors_never_replace_a_snapshot_or_disable_the_gate() {
    let p = Project::new("errors");
    for args in [
        &["--write-baseline", "out", "--fix"][..],
        &["--baseline", "out", "--since", "HEAD"],
        &["--since", "HEAD", "--diff"],
        &["--write-baseline", "out", "--baseline", "out"],
    ] {
        assert!(String::from_utf8_lossy(&p.run(args, 2).stderr).contains("cannot be used with"));
    }
    for (args, reason) in [
        (&["--prune-baseline"][..], "--baseline <PATH>"),
        (&["--write-baseline", "out", "-"], "require files on disk"),
        (
            &["--baseline", "out", "--stdin-filename", "stdin.py"],
            "require files on disk",
        ),
        (
            &["--since", "HEAD", "--exit-zero"],
            "requires a Git repository",
        ),
    ] {
        assert!(String::from_utf8_lossy(&p.run(args, 2).stderr).contains(reason));
    }
    for bad in [
        "invalid",
        "[1, []]",
        r#"{"version":2,"entries":[]}"#,
        r#"{"version":1,"entries":[{}]}"#,
    ] {
        p.write("out", bad);
        p.run(&["--baseline", "out", "--exit-zero"], 2);
    }
    p.write("data.py", "x = 1\n");
    p.run(&["--write-baseline", "data.py"], 2);
    assert_eq!(
        fs::read_to_string(p.0.join("data.py")).expect("source"),
        "x = 1\n"
    );
    p.commit();
    for reference in ["--since=--help", "--since=missing-ref"] {
        let out = p.run(&[reference], 2);
        assert!(String::from_utf8_lossy(&out.stderr).contains("Git ref"));
    }
    p.write("data.py", "x = (");
    p.run(&["--write-baseline", "debt.json"], 1);
    assert!(!p.0.join("debt.json").exists());
}

#[test]
fn tracked_renames_deletions_and_untracked_files_are_scoped() {
    let p = Project::new("git");
    let source = format!("{IMPORT}def f():\n    {BAD}");
    p.write("a.py", &source);
    p.write("other/b.py", &source);
    p.write(
        "xpx.toml",
        "extend-exclude = ['vendor']\n[per-file-ignores]\n'ignored.py' = ['pandas']\n",
    );
    p.write("vendor/skip.py", &source);
    p.commit();
    let dest = "-renamed \tfile.py";
    p.git(&["mv", "--", "a.py", dest]);
    p.since(&[], 0, 2, 0);
    // The unstaged edit is large enough to hide the staged rename from Git's combined diff.
    p.write(
        dest,
        &format!("{source}    {BAD}{}", "# change\n".repeat(30)),
    );
    p.since(&[], 1, 2, 0);
    p.git(&["rm", "-q", "other/b.py", "vendor/skip.py"]);
    p.since(&["other/b.py"], 0, 0, 1);
    p.since(&["other"], 0, 0, 1);
    p.write("ignored.py", &source);
    p.write("a.py", &source);
    // The old finding left this scope. It cannot mask its replacement.
    p.since(&["a.py"], 1, 0, 1);
    p.since(&[], 2, 1, 1);
}

#[test]
fn edited_import_and_sibling_reference_activate_unchanged_lines() {
    let p = Project::new("imports");
    p.write("a.py", &format!("import other as pd\n{BAD}"));
    p.write(
        "xpx.toml",
        "[references]\nsurname-reference-paths = ['refs.py', 'vendor']\nname-paths = ['names.py']\n",
    );
    p.write("refs.py", "\"\"\"No citations.\"\"\"\n");
    let citation = "\"\"\"Doc.\n\nReferences\n----------\nSmith, J. (2020).\n\"\"\"\n";
    p.write("other.py", citation);
    p.write(".gitignore", "/vendor/\n");
    p.write("vendor/refs.py", &citation.replace("Smith", "Miller"));
    p.write("names.py", "smith_rate = 1\nmiller_rate = 2\n");
    p.commit();
    p.write("a.py", &format!("{IMPORT}{BAD}"));
    p.git(&["add", "a.py"]);
    p.since(&["a.py"], 1, 0, 0);
    let check_names = || {
        let out = p.run(
            &[
                "--since",
                "HEAD",
                "--select",
                "python/source-derived-name",
                "names.py",
            ],
            1,
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains("1 new, 1 unchanged, 0 resolved"));
    };
    p.write("refs.py", citation);
    check_names();
    #[cfg(unix)]
    {
        fs::remove_file(p.0.join("refs.py")).expect("remove original");
        std::os::unix::fs::symlink("other.py", p.0.join("refs.py")).expect("link citation");
        check_names();
    }
}

#[cfg(unix)]
#[test]
fn explicit_links_preserve_walk_filters_and_prior_scope() {
    use std::os::unix::fs::symlink;

    let p = Project::new("link-scope");
    p.write("xpx.toml", "extend-exclude = ['link/skip.py']\n");
    for name in ["src/skip.py", "src/keep.py", "other/keep.py"] {
        p.write(name, &format!("{IMPORT}{BAD}"));
    }
    let link = p.0.join("link");
    symlink("src", &link).expect("old directory");
    p.commit();
    symlink("other/keep.py", p.0.join("added.py")).expect("new alias");
    p.since(&["added.py"], 0, 1, 0);
    p.git(&["mv", "src/skip.py", "src/visible.py"]);
    p.since(&["link"], 1, 1, 0);
    fs::remove_file(&link).expect("unlink");
    p.since(&["link/keep.py"], 0, 0, 1);
    p.json(&["--since", "HEAD", "link/never.py"], 2);
    symlink("typo", &link).expect("broken target");
    let broken = p.json(&["--since", "HEAD", "link"], 2);
    assert_eq!(broken["summary"]["resolved"], 0);
    fs::remove_file(&link).expect("unlink");
    symlink("other", link).expect("retarget");
    p.since(&["link"], 1, 0, 1);
    p.since(&["link", "other"], 0, 1, 1);
}

#[cfg(unix)]
#[test]
fn citation_link_selects_the_rule_and_its_suppressions_at_each_revision() {
    let p = Project::new("citation-link");
    p.write(
        "xpx.toml",
        "[references]\ncitation-paths = ['selected.py']\n",
    );
    for name in ["a.py", "b.py"] {
        p.write(
            name,
            "# Smith (2020)\npass  # xpx: ignore[python/citation-outside-references]\n",
        );
    }
    p.write(".gitignore", "/local.py\n");
    std::os::unix::fs::symlink("a.py", p.0.join("local.py")).expect("ignored link");
    let link = p.0.join("selected.py");
    std::os::unix::fs::symlink("local.py", &link).expect("old link");
    p.commit();
    fs::remove_file(&link).expect("remove link");
    std::os::unix::fs::symlink("b.py", link).expect("new link");
    let out = p.run(&["--since", "HEAD", "a.py", "b.py"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("2 new, 0 unchanged, 2 resolved"));
}

#[test]
fn notebooks_compare_cell_source_and_keep_cell_locations() {
    let p = Project::new("cells");
    let notebook = |source: &str| {
        let cells = [IMPORT,source].map(|s| json!({"cell_type":"code","execution_count":null,"metadata":{},"outputs":[],"source":s}));
        json!({"nbformat":4,"nbformat_minor":4,"metadata":{},"cells":cells}).to_string()
    };
    p.write("analysis.ipynb", &notebook(BAD));
    p.commit();
    p.json(&["--write-baseline", "base.json"], 0);
    p.write("analysis.ipynb", &notebook(&format!("\n{BAD}{BAD}")));
    p.since(&[], 1, 1, 0);
    let report = p.json(&["--baseline", "base.json"], 1);
    assert_eq!(report["diagnostics"][0]["cell"], 2);
    assert_eq!(report["diagnostics"][0]["line"], 3);
}

#[test]
fn narrow_checks_do_not_match_a_different_file_with_the_same_name() {
    let p = Project::new("narrow");
    let source = format!("{IMPORT}{BAD}");
    p.write("a.py", &source);
    p.write("src/a.py", "");
    p.json(&["--write-baseline", "debt.json"], 0);
    p.write("src/a.py", &source);
    p.write("ci/xpx.toml", "");
    for args in [&["src/a.py"][..], &["--config", "ci/xpx.toml", "src"]] {
        let report = p.json(&[&["--baseline", "debt.json"][..], args].concat(), 1);
        assert_eq!(
            report["summary"],
            json!({"new":1,"unchanged":0,"resolved":0})
        );
    }
}

#[test]
fn only_previously_checkable_sources_can_supply_matches() {
    let p = Project::new("eligibility");
    p.write("xpx.toml", "extend-exclude = ['vendor']\n");
    p.write("vendor/old.py", &format!("{IMPORT}{BAD}"));
    p.write("notes.txt", &format!("{IMPORT}\n{BAD}"));
    p.write("broken.ipynb", "invalid JSON");
    p.write("d/legacy.py", &format!("{IMPORT}# old\n{BAD}"));
    p.commit();
    p.write(".ignore", "legacy.py\n");
    p.write("d/.gitignore", "!legacy.py\n");
    p.git(&["mv", "d/legacy.py", "visible.py"]);
    p.git(&["mv", "vendor/old.py", "new.py"]);
    p.git(&["mv", "notes.txt", "notes.py"]);
    fs::remove_file(p.0.join("broken.ipynb")).expect("delete");
    p.since(&[], 3, 0, 0);
    p.git(&["mv", "notes.py", "vendor/notes.py"]);
    p.since(&["vendor"], 1, 0, 1);
}

#[test]
fn module_and_definition_findings_survive_unrelated_edits() {
    let p = Project::new("header");
    let signature = "def f(user_id: int, order_id: int):";
    p.write("utils.py", &format!("{signature}\n    return 1\n"));
    p.commit();
    p.write("utils.py", &format!("\n{signature}\n    return 2\n"));
    let out = p.run(
        &[
            "--since",
            "HEAD",
            "--select",
            "python/id-without-newtype,python/vague-module-name",
        ],
        0,
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("2 unchanged"));
}

#[test]
fn matching_loop_headers_cannot_mask_new_element_computations() {
    let p = Project::new("loop");
    let code = |body: &str| {
        format!(
            "import numpy as np\na = np.empty(n)\nb = np.empty(n)\nfor i in range(n):\n    {body}\n"
        )
    };
    p.write("a.py", &code("a[i] = x[i] + 1"));
    p.commit();
    p.write("a.py", &code("b[i] = y[i] * 5"));
    let out = p.run(&["--since", "HEAD", "--select", "numpy/element-loop"], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 new, 0 unchanged, 1 resolved"));
}

#[test]
fn comment_and_logging_edits_preserve_findings_but_changed_draws_do_not() {
    let p = Project::new("draws");
    let source = format!(
        "{IMPORT}df['pair'].apply(\n    pd.Series\n)\nimport numpy as np\nasync def f(rng):\n    async for _ in range(3):\n        rng.normal()\n"
    );
    p.write("a.py", &source);
    p.commit();
    let edited = source
        .replace("pd.Series", "pd.Series  # expand")
        .replace("rng.normal()", "logger.info(a.shape)\n        rng.normal()");
    p.write("a.py", &edited);
    p.since(&[], 0, 1, 0);
    let args = ["--since", "HEAD", "--select", "numpy/random-draw-loop"];
    assert!(String::from_utf8_lossy(&p.run(&args, 0).stderr).contains("1 unchanged"));
    p.write("a.py", &edited.replace("normal", "uniform"));
    assert!(
        String::from_utf8_lossy(&p.run(&args, 1).stderr).contains("1 new, 0 unchanged, 1 resolved")
    );
}

#[cfg(feature = "typed")]
#[test]
fn unchanged_consumer_loses_solver_warning_when_helper_drops_scipy() {
    let p = Project::new("solver-import");
    p.write("consumer.py", "from helper import run\nx = run(f).x\n");
    p.write(
        "helper.py",
        "from scipy.optimize import minimize\ndef run(f): return minimize(f, [1.])\n",
    );
    p.commit();
    p.write("helper.py", "def run(f): return point(f)\n");
    let report = p.json_for(
        "scipy/unchecked-solver-convergence",
        &["--since", "HEAD", "consumer.py"],
        0,
    );
    assert_eq!(
        report["summary"],
        json!({"new":0,"unchanged":0,"resolved":1})
    );
}

#[cfg(feature = "typed")]
#[test]
fn unchanged_consumer_tracks_imported_return_type_in_both_directions() {
    const COLLECT: &str = "polars/polars-collect-in-loop";
    const EAGER: &str = "import polars as pl\ndef frame(): return pl.DataFrame()\n";
    const LAZY: &str = "import polars as pl\ndef frame(): return pl.LazyFrame()\n";
    let p = Project::new("typed-import");
    p.write(
        "consumer.py",
        "import polars\nfrom helper import frame\nfor i in range(2):\n    frame().collect()\n",
    );
    p.write("helper.py", EAGER);
    p.commit();
    p.write("helper.py", LAZY);
    let since = ["--since", "HEAD", "consumer.py"];
    let added = p.json_for(COLLECT, &since, 1);
    assert_eq!(
        added["summary"],
        json!({"new":1,"unchanged":0,"resolved":0})
    );
    assert_eq!(added["diagnostics"][0]["rule"], COLLECT);
    p.commit();
    let stored = p.json_for(COLLECT, &["--write-baseline", "debt.json"], 0);
    assert_eq!(stored[0]["rule"], COLLECT);
    let baseline = ["--baseline", "debt.json"];
    assert_eq!(p.json_for(COLLECT, &baseline, 0)["summary"]["unchanged"], 1);
    p.write("helper.py", EAGER);
    for args in [&since[..], &baseline[..]] {
        let resolved = p.json_for(COLLECT, args, 0);
        assert_eq!(
            resolved["summary"],
            json!({"new":0,"unchanged":0,"resolved":1})
        );
        assert_eq!(resolved["diagnostics"], json!([]));
    }
}
