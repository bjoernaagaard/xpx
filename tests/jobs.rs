use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR_ID: AtomicUsize = AtomicUsize::new(0);

fn fresh_temp_dir(label: &str) -> PathBuf {
    let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("xpx-jobs-{label}-{}-{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn populate_multi_file_fixture(root: &Path) {
    let src = root.join("src");
    fs::create_dir_all(&src).expect("create src dir");

    fs::write(
        root.join("xpx.toml"),
        r#"[references]
citation-paths = ["src"]
name-paths = ["src"]
banned-words = ["webel", "mstl"]
surname-reference-paths = ["src"]
title-acronym-paths = ["src"]
"#,
    )
    .expect("write xpx.toml");

    fs::write(
        src.join("a_imports.py"),
        "import typing as typing\nfrom billing.invoices import Invoice as Bill\nx = Bill()\n",
    )
    .expect("write a_imports.py");

    fs::write(
        src.join("b_arch.py"),
        "from arch import arch_model\nres = arch_model(returns).fit(disp='off')\nres.forecast(horizon=5, reindex=False)\n",
    )
    .expect("write b_arch.py");

    fs::write(
        src.join("c_pandas.py"),
        "import pandas as pd\ndf = pd.DataFrame({'pair': [[1, 2]]})\nparts = df['pair'].apply(pd.Series)\n",
    )
    .expect("write c_pandas.py");

    fs::write(
        src.join("d_refs.py"),
        r#"def webel_helper(mstl_window: int) -> int:
    """Smooth series following Smith et al. (2020).

    References
    ----------
    Kovacs, A. (2024). "QRTZ: Fast Seasonal Smoothing."
    """
    return mstl_window
"#,
    )
    .expect("write d_refs.py");

    fs::write(
        src.join("e_refs_consumer.py"),
        "def kovacs_qrtz_step(x: int) -> int:\n    return x + 1\n",
    )
    .expect("write e_refs_consumer.py");

    fs::write(src.join("f_clean.py"), "VALUE = 42\n").expect("write f_clean.py");
}

fn run_xpx(cwd: &Path, args: &[&str], env_remove: &[&str], env_set: &[(&str, &str)]) -> Output {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let mut cmd = Command::new(bin);
    cmd.current_dir(cwd).args(args);
    for key in env_remove {
        cmd.env_remove(key);
    }
    for (k, v) in env_set {
        cmd.env(k, v);
    }
    cmd.output().expect("execute xpx")
}

#[cfg(feature = "typed")]
#[test]
fn scipy_helper_outside_partial_scan_still_supplies_evidence() {
    let root = fresh_temp_dir("solver-targets");
    fs::write(
        root.join("consumer.py"),
        "from helper import solve\ndef use(f): return solve(f).x\n",
    )
    .unwrap();
    fs::write(
        root.join("helper.py"),
        "from scipy.optimize import minimize\ndef solve(f): return minimize(f, 1)\n",
    )
    .unwrap();
    fs::write(root.join("other.py"), "answer = 42\n").unwrap();
    let run = |paths: &[&str]| {
        let mut args = vec![
            "check",
            "--select",
            "scipy/unchecked-solver-convergence",
            "--format",
            "json",
        ];
        args.extend_from_slice(paths);
        let out = run_xpx(&root, &args, &[], &[]);
        assert_eq!(out.status.code(), Some(1), "{paths:?}: {out:?}");
        let findings: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["evidence"][0]["path"], "helper.py");
        findings
    };
    let expected = run(&["consumer.py"]);
    assert_eq!(run(&["consumer.py", "other.py"]), expected);
    assert_eq!(run(&["consumer.py", "helper.py"]), expected);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "typed")]
#[test]
fn scipy_solver_evidence_follows_the_import_and_is_stable_across_workers() {
    let root = fresh_temp_dir("solver");
    let helper = r"from scipy.optimize import minimize, OptimizeResult

def solve(f):
    return minimize(f, 1)

def check_convergence(result):
    if not result.success:
        raise ValueError()

def checked(f) -> OptimizeResult:
    result = minimize(f, 1)
    check_convergence(result)
    return result

def unknown():
    return mystery()
";
    fs::write(root.join("helper.py"), helper).unwrap();
    fs::write(
        root.join("consumer.py"),
        r"# Imports below the function still resolve at runtime.
def bad(f):
    result = run(f)
    alias = result
    return alias.x

def good(f):
    result = run(f)
    check_convergence(result)
    return result.fun

def others(f):
    return checked(f).x, unknown().fun

from helper import solve as run, check_convergence, checked, unknown
",
    )
    .unwrap();
    let run = |jobs, format| {
        let out = run_xpx(
            &root,
            &[
                "check",
                "--select",
                "scipy/unchecked-solver-convergence",
                "--jobs",
                jobs,
                "--format",
                format,
                ".",
            ],
            &[],
            &[],
        );
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let json = run("1", "json");
    assert_eq!(json, run("4", "json"));
    let items: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(items.len(), 1, "{json}");
    assert_eq!(items[0]["line"], 5);
    let origin = &items[0]["evidence"][0];
    assert_eq!(origin["kind"], "type");
    assert_eq!(origin["matched_fqns"][0]["name"], "OptimizeResult");
    assert_eq!(origin["path"], "helper.py");
    assert_eq!(origin["location"]["line"], 4);
    let pretty = run("1", "pretty");
    assert_eq!(pretty, run("4", "pretty"));
    assert!(
        pretty.contains("note: helper.py:4:12: inferred type `scipy.optimize.OptimizeResult`"),
        "{pretty}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn jobs_1_and_jobs_4_produce_byte_identical_outputs_across_modes_and_references() {
    let fixture = fresh_temp_dir("determinism");
    populate_multi_file_fixture(&fixture);

    let modes: &[&[&str]] = &[
        &["check", "src"],
        &["check", "--format", "concise", "src"],
        &["check", "--format", "json", "src"],
        &["check", "--format", "sarif", "src"],
        &["check", "--statistics", "src"],
        &["check", "--statistics", "--format", "json", "src"],
        &["check", "--diff", "--unsafe-fixes", "src"],
    ];

    for mode_args in modes {
        let mut args_j1 = vec!["check", "--jobs", "1"];
        args_j1.extend_from_slice(&mode_args[1..]);
        let mut args_j4 = vec!["check", "--jobs", "4"];
        args_j4.extend_from_slice(&mode_args[1..]);

        let out_j1 = run_xpx(&fixture, &args_j1, &["RAYON_NUM_THREADS"], &[]);
        let out_j4 = run_xpx(&fixture, &args_j4, &["RAYON_NUM_THREADS"], &[]);

        assert_eq!(
            out_j1.status.code(),
            Some(1),
            "expected findings for {mode_args:?}, stderr: {}",
            String::from_utf8_lossy(&out_j1.stderr)
        );
        assert_eq!(out_j1.status.code(), out_j4.status.code(), "{mode_args:?}");
        assert_eq!(
            out_j1.stdout, out_j4.stdout,
            "stdout mismatch for {mode_args:?}"
        );
        assert_eq!(
            out_j1.stderr, out_j4.stderr,
            "stderr mismatch for {mode_args:?}"
        );
    }

    // Also verify the `-j` short flag matches `--jobs 4` and reference-rule diagnostics fired.
    let json_j4 = run_xpx(
        &fixture,
        &["check", "--jobs", "4", "--format", "json", "src"],
        &["RAYON_NUM_THREADS"],
        &[],
    );
    let json_short = run_xpx(
        &fixture,
        &["check", "-j", "2", "--format", "json", "src"],
        &["RAYON_NUM_THREADS"],
        &[],
    );
    assert_eq!(json_j4.stdout, json_short.stdout);
    let items: Vec<serde_json::Value> =
        serde_json::from_slice(&json_j4.stdout).expect("valid json diagnostics");
    assert!(
        items
            .iter()
            .any(|item| item["rule"] == "python/source-derived-name"),
        "expected reference rule python/source-derived-name in output: {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| item["rule"] == "python/citation-outside-references"),
        "expected reference rule python/citation-outside-references in output: {items:?}"
    );

    let _ = fs::remove_dir_all(&fixture);
}

#[test]
fn jobs_1_and_jobs_4_produce_byte_identical_fix_results_on_disk() {
    let dir_j1 = fresh_temp_dir("fix-j1");
    let dir_j4 = fresh_temp_dir("fix-j4");
    populate_multi_file_fixture(&dir_j1);
    populate_multi_file_fixture(&dir_j4);

    let out_j1 = run_xpx(
        &dir_j1,
        &[
            "check",
            "--jobs",
            "1",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
            "src",
        ],
        &["RAYON_NUM_THREADS"],
        &[],
    );
    let out_j4 = run_xpx(
        &dir_j4,
        &[
            "check",
            "--jobs",
            "4",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
            "src",
        ],
        &["RAYON_NUM_THREADS"],
        &[],
    );

    assert_eq!(out_j1.status.code(), out_j4.status.code());
    assert_eq!(out_j1.stdout, out_j4.stdout);
    assert_eq!(out_j1.stderr, out_j4.stderr);

    for filename in [
        "a_imports.py",
        "b_arch.py",
        "c_pandas.py",
        "d_refs.py",
        "e_refs_consumer.py",
        "f_clean.py",
    ] {
        let content_j1 = fs::read(dir_j1.join("src").join(filename)).expect("read j1 file");
        let content_j4 = fs::read(dir_j4.join("src").join(filename)).expect("read j4 file");
        assert_eq!(
            content_j1, content_j4,
            "fixed file {filename} differed between --jobs 1 and --jobs 4"
        );
    }

    // Non-vacuity check: verify autofixes actually modified files on disk.
    let fixed_imports = fs::read_to_string(dir_j1.join("src/a_imports.py")).expect("read fixed");
    assert!(
        !fixed_imports.contains("import typing as typing"),
        "expected autofix to rewrite a_imports.py, got:\n{fixed_imports}"
    );

    let _ = fs::remove_dir_all(&dir_j1);
    let _ = fs::remove_dir_all(&dir_j4);
}

#[test]
fn invalid_jobs_value_exits_with_code_2() {
    let fixture = fresh_temp_dir("invalid");
    fs::write(fixture.join("ok.py"), "x = 1\n").expect("write ok.py");

    // End-to-end exit-code smoke check (full Clap matrix is unit-tested in src/cli.rs).
    let out = run_xpx(
        &fixture,
        &["check", "--jobs", "0", "ok.py"],
        &["RAYON_NUM_THREADS"],
        &[],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "expected exit 2 for --jobs 0, got {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.stderr.is_empty(),
        "expected error message on stderr for --jobs 0"
    );

    let above_max = (rayon::max_num_threads() + 1).to_string();
    let over = run_xpx(
        &fixture,
        &["check", "--jobs", &above_max, "ok.py"],
        &["RAYON_NUM_THREADS"],
        &[],
    );
    assert_eq!(
        over.status.code(),
        Some(2),
        "expected exit 2 for --jobs {above_max}, got {:?}, stderr: {}",
        over.status.code(),
        String::from_utf8_lossy(&over.stderr)
    );
    assert!(
        String::from_utf8_lossy(&over.stderr).contains("maximum supported worker count"),
        "expected clear bound message, got: {}",
        String::from_utf8_lossy(&over.stderr)
    );

    let _ = fs::remove_dir_all(&fixture);
}

#[test]
fn omitted_jobs_allows_rayon_num_threads_env_and_matches_jobs_1() {
    let fixture = fresh_temp_dir("rayon-env");
    populate_multi_file_fixture(&fixture);

    // When `--jobs` is omitted, `xpx` does not call `build_global()`, so Rayon reads
    // `RAYON_NUM_THREADS` natively and produces identical diagnostics to `--jobs 1`.
    let out_env = run_xpx(
        &fixture,
        &["check", "--format", "json", "src"],
        &[],
        &[("RAYON_NUM_THREADS", "1")],
    );
    let out_j1 = run_xpx(
        &fixture,
        &["check", "--jobs", "1", "--format", "json", "src"],
        &["RAYON_NUM_THREADS"],
        &[],
    );

    assert_eq!(out_env.status.code(), Some(1));
    assert_eq!(out_env.status.code(), out_j1.status.code());
    assert_eq!(out_env.stdout, out_j1.stdout);
    assert_eq!(out_env.stderr, out_j1.stderr);

    let _ = fs::remove_dir_all(&fixture);
}

#[test]
fn jobs_1_works_cleanly_with_stdin() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let source = "import typing as typing\nx = 1\n";

    // Check mode with stdin + --stdin-filename + --jobs 1
    let mut child = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--jobs",
            "1",
            "--format",
            "json",
            "-",
            "--stdin-filename",
            "virtual.py",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xpx check stdin");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(source.as_bytes())
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait xpx stdin");
    assert_eq!(out.status.code(), Some(1));
    let items: Vec<serde_json::Value> =
        serde_json::from_slice(&out.stdout).expect("valid stdin json");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["rule"], "python/import-alias");
    assert_eq!(items[0]["path"], "virtual.py");

    // Stdin --fix mode with --jobs 1
    let mut fix_child = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--jobs",
            "1",
            "--fix",
            "-",
            "--stdin-filename",
            "virtual.py",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xpx check --fix stdin");
    fix_child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(source.as_bytes())
        .expect("write stdin");
    let fix_out = fix_child.wait_with_output().expect("wait xpx stdin fix");
    assert_eq!(fix_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&fix_out.stdout),
        "import typing\nx = 1\n"
    );
}
