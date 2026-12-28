use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run_stdin(bin: &str, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xpx");
    if let Err(err) = child.stdin.as_mut().expect("piped stdin").write_all(input) {
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::BrokenPipe,
            "write stdin: {err}"
        );
    }
    child.wait_with_output().expect("wait xpx")
}

const MULTIPASS_FIXTURE: &str = "\
import typing as typing
import pymc as pymc
from arch import arch_model
import pandas as pd

def run(y, df):
    _ = pymc.Normal(\"x\", mu=0, sd=1)
    _ = df[\"pair\"].apply(pd.Series)
    return arch_model(y).fit().forecast(horizon=3, reindex=False)
";

const MULTIPASS_SELECTOR: &str =
    "python/import-alias,pymc/removed-sd-parameter,arch/reindex-is-default,pandas/apply-pd-series";

#[test]
fn diff_preview_safe_is_read_only_and_matches_fix_byte_for_byte_multipass() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-safe-parity-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let diff_target = tmp.join("diff_copy.py");
    let fix_safe_target = tmp.join("fix_safe_copy.py");
    fs::write(&diff_target, MULTIPASS_FIXTURE).expect("write diff copy");
    fs::write(&fix_safe_target, MULTIPASS_FIXTURE).expect("write fix safe copy");
    let orig_mtime = fs::metadata(&diff_target)
        .expect("stat diff copy")
        .modified()
        .expect("mtime");

    let diff_safe = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--diff",
        ])
        .arg(&diff_target)
        .output()
        .expect("run safe --diff");
    assert_eq!(diff_safe.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&diff_target).expect("read after safe diff"),
        MULTIPASS_FIXTURE,
        "--diff must not modify files on disk"
    );
    assert_eq!(
        fs::metadata(&diff_target)
            .expect("stat after safe diff")
            .modified()
            .expect("mtime"),
        orig_mtime,
        "--diff must not touch file mtime"
    );
    let diff_safe_stdout = String::from_utf8_lossy(&diff_safe.stdout);
    assert!(
        diff_safe_stdout.contains(&format!("--- {}", diff_target.display()))
            && diff_safe_stdout.contains(&format!("+++ {}", diff_target.display()))
            && diff_safe_stdout.contains("@@ "),
        "{diff_safe_stdout}"
    );
    assert!(
        diff_safe_stdout.contains("-import typing as typing")
            && diff_safe_stdout.contains("+import typing")
            && diff_safe_stdout.contains("-import pymc as pymc")
            && diff_safe_stdout.contains("+import pymc")
            && diff_safe_stdout.contains("sigma=1"),
        "expected safe multi-pass diffs:\n{diff_safe_stdout}"
    );
    assert!(
        !diff_safe_stdout.contains("-    return arch_model")
            && !diff_safe_stdout.contains("pd.DataFrame("),
        "unsafe fix must not be applied without --unsafe-fixes:\n{diff_safe_stdout}"
    );

    let fix_safe = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--fix",
        ])
        .arg(&fix_safe_target)
        .output()
        .expect("run safe --fix");
    assert_eq!(fix_safe.status.code(), Some(1));
    let fixed_safe_disk = fs::read_to_string(&fix_safe_target).expect("read safe fixed");

    let rule_set = xpx::registry::RuleSet::from_selectors(
        &MULTIPASS_SELECTOR
            .split(',')
            .map(String::from)
            .collect::<Vec<_>>(),
        &[],
    )
    .expect("valid selectors");
    let lib_safe_diff = xpx::check_file(
        &diff_target,
        &xpx::CheckOptions {
            rule_set,
            fix_output: xpx::FixOutput::Diff,
            ..xpx::CheckOptions::default()
        },
    );
    assert_eq!(
        lib_safe_diff.diff.as_ref().map(|d| d.fixed.as_str()),
        Some(fixed_safe_disk.as_str()),
        "safe --diff output must match --fix byte-for-byte"
    );
    assert_eq!(
        fs::read_to_string(&diff_target).expect("still untouched"),
        MULTIPASS_FIXTURE
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn diff_preview_unsafe_is_read_only_and_matches_fix_byte_for_byte() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-unsafe-parity-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let diff_target = tmp.join("diff_copy.py");
    let fix_unsafe_target = tmp.join("fix_unsafe_copy.py");
    fs::write(&diff_target, MULTIPASS_FIXTURE).expect("write diff copy");
    fs::write(&fix_unsafe_target, MULTIPASS_FIXTURE).expect("write fix unsafe copy");
    let orig_mtime = fs::metadata(&diff_target)
        .expect("stat diff copy")
        .modified()
        .expect("mtime");

    let diff_unsafe = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--diff",
            "--unsafe-fixes",
        ])
        .arg(&diff_target)
        .output()
        .expect("run unsafe --diff");
    assert_eq!(diff_unsafe.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&diff_target).expect("read after unsafe diff"),
        MULTIPASS_FIXTURE,
        "--diff --unsafe-fixes must not modify files on disk"
    );
    assert_eq!(
        fs::metadata(&diff_target)
            .expect("stat after unsafe diff")
            .modified()
            .expect("mtime"),
        orig_mtime
    );
    let diff_unsafe_stdout = String::from_utf8_lossy(&diff_unsafe.stdout);
    assert!(
        diff_unsafe_stdout.contains("-    _ = df[\"pair\"].apply(pd.Series)")
            && diff_unsafe_stdout.contains("pd.DataFrame(")
            && diff_unsafe_stdout
                .contains("-    return arch_model(y).fit().forecast(horizon=3, reindex=False)")
            && diff_unsafe_stdout.contains("+    return arch_model(y).fit().forecast(horizon=3)"),
        "{diff_unsafe_stdout}"
    );

    let fix_unsafe = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--fix",
            "--unsafe-fixes",
        ])
        .arg(&fix_unsafe_target)
        .output()
        .expect("run unsafe --fix");
    assert_eq!(fix_unsafe.status.code(), Some(0));
    let fixed_unsafe_disk = fs::read_to_string(&fix_unsafe_target).expect("read unsafe fixed");

    let rule_set = xpx::registry::RuleSet::from_selectors(
        &MULTIPASS_SELECTOR
            .split(',')
            .map(String::from)
            .collect::<Vec<_>>(),
        &[],
    )
    .expect("valid selectors");
    let lib_unsafe_diff = xpx::check_file(
        &diff_target,
        &xpx::CheckOptions {
            rule_set,
            fix_output: xpx::FixOutput::Diff,
            unsafe_fixes: true,
            ..xpx::CheckOptions::default()
        },
    );
    assert_eq!(
        lib_unsafe_diff.diff.as_ref().map(|d| d.fixed.as_str()),
        Some(fixed_unsafe_disk.as_str()),
        "unsafe --diff output must match --fix --unsafe-fixes byte-for-byte"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn diff_preview_handles_crlf_and_missing_trailing_newline() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-newlines-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let crlf_src = "import typing as typing\r\nx = 1\r\n";
    let crlf_diff = tmp.join("crlf_diff.py");
    let crlf_fix = tmp.join("crlf_fix.py");
    fs::write(&crlf_diff, crlf_src).expect("write crlf diff");
    fs::write(&crlf_fix, crlf_src).expect("write crlf fix");

    let crlf_out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--diff",
        ])
        .arg(&crlf_diff)
        .output()
        .expect("run crlf diff");
    assert_eq!(crlf_out.status.code(), Some(1));
    assert_eq!(
        fs::read(&crlf_diff).expect("read crlf"),
        crlf_src.as_bytes()
    );
    let crlf_stdout = String::from_utf8_lossy(&crlf_out.stdout);
    assert!(
        crlf_stdout.contains("-import typing as typing\r\n+import typing\r\n"),
        "expected CRLF preserved in diff:\n{crlf_stdout:?}"
    );

    let no_nl_src = "import typing as typing";
    let no_nl_diff = tmp.join("no_nl_diff.py");
    let no_nl_fix = tmp.join("no_nl_fix.py");
    fs::write(&no_nl_diff, no_nl_src).expect("write no_nl diff");
    fs::write(&no_nl_fix, no_nl_src).expect("write no_nl fix");

    let no_nl_out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--diff",
        ])
        .arg(&no_nl_diff)
        .output()
        .expect("run no_nl diff");
    assert_eq!(no_nl_out.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&no_nl_diff).expect("read no_nl"),
        no_nl_src
    );
    let no_nl_stdout = String::from_utf8_lossy(&no_nl_out.stdout);
    assert!(
        no_nl_stdout.contains("\\ No newline at end of file"),
        "expected missing newline hint:\n{no_nl_stdout}"
    );

    let rule_set =
        xpx::registry::RuleSet::from_selectors(&["python/import-alias".to_string()], &[])
            .expect("valid selector");
    for (diff_path, fix_path) in [(&crlf_diff, &crlf_fix), (&no_nl_diff, &no_nl_fix)] {
        let fix_run = Command::new(bin)
            .args([
                "check",
                "--no-config",
                "--select",
                "python/import-alias",
                "--fix",
            ])
            .arg(fix_path)
            .output()
            .expect("run fix");
        assert_eq!(fix_run.status.code(), Some(0));
        let fixed_bytes = fs::read_to_string(fix_path).expect("read fixed");
        let preview = xpx::check_file(
            diff_path,
            &xpx::CheckOptions {
                rule_set: rule_set.clone(),
                fix_output: xpx::FixOutput::Diff,
                ..xpx::CheckOptions::default()
            },
        );
        assert_eq!(
            preview.diff.as_ref().map(|d| d.fixed.as_str()),
            Some(fixed_bytes.as_str())
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn diff_preview_sorts_multiple_files_deterministically_and_supports_stdin() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-multi-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).expect("create src");

    let file_z = tmp.join("z.py");
    let file_a = tmp.join("a.py");
    let file_clean = tmp.join("clean.py");
    fs::write(&file_z, "import typing as typing\n").expect("write z.py");
    fs::write(
        &file_a,
        "import pymc as pm\nx = pm.Normal('x', mu=0, sd=1)\n",
    )
    .expect("write a.py");
    fs::write(&file_clean, "x = 1\n").expect("write clean.py");

    let out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias,pymc/removed-sd-parameter",
            "--diff",
        ])
        .arg(&file_z)
        .arg(&file_clean)
        .arg(&file_a)
        .output()
        .expect("run multi-file diff");
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let pos_a = stdout
        .find(&format!("--- {}", file_a.display()))
        .expect("a.py header");
    let pos_z = stdout
        .find(&format!("--- {}", file_z.display()))
        .expect("z.py header");
    assert!(pos_a < pos_z, "expected a.py before z.py:\n{stdout}");
    assert!(
        !stdout.contains("clean.py"),
        "clean file must not appear in diff:\n{stdout}"
    );

    fs::write(
        tmp.join("xpx.toml"),
        "format = \"json\"\nunsafe-fixes = true\nselect = [\"arch/reindex-is-default\", \"python/import-alias\"]\n",
    )
    .expect("write xpx.toml");

    let virtual_path = tmp.join("src/virtual_diff.py");
    let virtual_str = virtual_path.to_str().expect("utf8 path");
    let stdin_src =
        b"from arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n";
    let stdin_diff = run_stdin(
        bin,
        &["check", "--stdin-filename", virtual_str, "--diff"],
        stdin_src,
    );
    assert_eq!(stdin_diff.status.code(), Some(1));
    assert!(
        !virtual_path.exists(),
        "--diff on stdin must not write disk"
    );
    let stdin_stdout = String::from_utf8_lossy(&stdin_diff.stdout);
    assert!(
        stdin_stdout.starts_with(&format!("--- {virtual_str}\n+++ {virtual_str}\n")),
        "expected unified diff with virtual path header:\n{stdin_stdout}"
    );
    assert!(
        stdin_stdout.contains("-arch_model(y).fit().forecast(horizon=3, reindex=False)")
            && stdin_stdout.contains("+arch_model(y).fit().forecast(horizon=3)"),
        "{stdin_stdout}"
    );

    let bare_stdin = run_stdin(
        bin,
        &[
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--diff",
            "-",
        ],
        b"import typing as typing\n",
    );
    assert_eq!(bare_stdin.status.code(), Some(1));
    let bare_stdout = String::from_utf8_lossy(&bare_stdin.stdout);
    assert!(
        bare_stdout.starts_with("--- -\n+++ -\n"),
        "expected `-` diff header:\n{bare_stdout}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn diff_preview_exit_codes_and_severity_gating() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-exits-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let selector = "python/import-alias,arch/reindex-is-default,pymc/removed-sd-parameter";
    let info_file = tmp.join("info.py");
    fs::write(&info_file, "import typing as typing\n").expect("write info.py");

    let diff_default = Command::new(bin)
        .args(["check", "--no-config", "--select", selector, "--diff"])
        .arg(&info_file)
        .output()
        .expect("run default diff");
    assert_eq!(diff_default.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&diff_default.stdout).contains("+import typing"));

    for flag in [
        vec!["--exit-zero"],
        vec!["--fail-on", "never"],
        vec!["--fail-on", "warning"],
    ] {
        let out = Command::new(bin)
            .args(["check", "--no-config", "--select", selector, "--diff"])
            .args(&flag)
            .arg(&info_file)
            .output()
            .expect("run non-blocking diff");
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected exit 0 for advisory diff with {flag:?}"
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("+import typing"),
            "diff should still be printed for {flag:?}"
        );
    }

    let hidden = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            selector,
            "--diff",
            "--min-severity",
            "warning",
        ])
        .arg(&info_file)
        .output()
        .expect("run hidden diff");
    assert_eq!(hidden.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&hidden.stdout), "");

    let err_file = tmp.join("err.py");
    fs::write(
        &err_file,
        "import typing as typing\nimport pymc as pm\nx = pm.Normal('x', mu=0, sd=1)\n",
    )
    .expect("write err.py");

    let fail_warn = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            selector,
            "--diff",
            "--fail-on",
            "warning",
        ])
        .arg(&err_file)
        .output()
        .expect("run blocking diff");
    assert_eq!(fail_warn.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&fail_warn.stdout).contains("sigma=1"));

    let exit_zero_err = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            selector,
            "--diff",
            "--exit-zero",
        ])
        .arg(&err_file)
        .output()
        .expect("run exit-zero blocking diff");
    assert_eq!(exit_zero_err.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&exit_zero_err.stdout).contains("sigma=1"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn diff_preview_errors_conflicts_and_version_gated_promotion() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-ver-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let clean = tmp.join("clean.py");
    fs::write(&clean, "x = 1\n").expect("write clean.py");
    let clean_out = Command::new(bin)
        .args(["check", "--no-config", "--diff"])
        .arg(&clean)
        .output()
        .expect("run clean diff");
    assert_eq!(clean_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&clean_out.stdout), "");

    let broken = tmp.join("broken.py");
    fs::write(&broken, "def broken(:\n    pass\n").expect("write broken.py");
    let syn_out = Command::new(bin)
        .args(["check", "--no-config", "--diff", "--exit-zero"])
        .arg(&broken)
        .output()
        .expect("run syntax error diff");
    assert_eq!(syn_out.status.code(), Some(1));

    let missing_out = Command::new(bin)
        .args(["check", "--no-config", "--diff", "--exit-zero"])
        .arg(tmp.join("missing.py"))
        .output()
        .expect("run missing diff");
    assert_eq!(missing_out.status.code(), Some(2));

    for invalid in [
        vec!["--diff", "--fix"],
        vec!["--diff", "--statistics"],
        vec!["--unsafe-fixes"],
    ] {
        let out = Command::new(bin)
            .arg("check")
            .args(&invalid)
            .arg(&clean)
            .output()
            .expect("run invalid flags");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {invalid:?}"
        );
    }

    let versioned_dir = tmp.join("versioned");
    fs::create_dir_all(&versioned_dir).expect("create versioned dir");
    fs::write(
        versioned_dir.join("pyproject.toml"),
        "[project]\nname = \"demo\"\ndependencies = [\"arch>=6.2\"]\n",
    )
    .expect("write pyproject.toml");
    let arch_file = versioned_dir.join("model.py");
    fs::write(
        &arch_file,
        "from arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n",
    )
    .expect("write model.py");

    let promoted_diff = Command::new(bin)
        .args(["check", "--select", "arch/reindex-is-default", "--diff"])
        .arg(&arch_file)
        .output()
        .expect("run version-promoted diff");
    assert_eq!(promoted_diff.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&promoted_diff.stdout)
            .contains("+arch_model(y).fit().forecast(horizon=3)")
    );

    let promoted_json = Command::new(bin)
        .args([
            "check",
            "--select",
            "arch/reindex-is-default",
            "--format",
            "json",
        ])
        .arg(&arch_file)
        .output()
        .expect("run version-promoted json");
    let promoted_items: serde_json::Value =
        serde_json::from_slice(&promoted_json.stdout).expect("valid json");
    assert_eq!(promoted_items[0]["fix"]["applicability"], "safe");

    let unpromoted_json = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "arch/reindex-is-default",
            "--format",
            "json",
        ])
        .arg(&arch_file)
        .output()
        .expect("run unpromoted json");
    let unpromoted_items: serde_json::Value =
        serde_json::from_slice(&unpromoted_json.stdout).expect("valid json");
    assert_eq!(unpromoted_items[0]["fix"]["applicability"], "unsafe");

    let _ = fs::remove_dir_all(&tmp);
}

const SHOW_FIXES_SOURCE: &str = "\
import typing as typing
import pymc as pm
import pandas as pd
from arch import arch_model

def run(y, df):
    _ = pm.Normal('x', mu=0, sd=1)
    a = df['a'].apply(pd.Series)
    b = df['b'].apply(pd.Series)
    return a, b, arch_model(y).fit().forecast(horizon=3, reindex=False)
";

#[test]
fn show_fixes_summarizes_diff_and_pretty_suggestions() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-show-fixes-diff-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let diff_file = tmp.join("diff_sample.py");
    fs::write(&diff_file, SHOW_FIXES_SOURCE).expect("write diff_sample.py");

    let diff_show = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--diff",
            "--unsafe-fixes",
            "--show-fixes",
        ])
        .arg(&diff_file)
        .output()
        .expect("run diff --show-fixes");
    assert_eq!(diff_show.status.code(), Some(1));
    let diff_stdout = String::from_utf8_lossy(&diff_show.stdout);
    let diff_stderr = String::from_utf8_lossy(&diff_show.stderr);
    assert!(diff_stdout.starts_with("--- "), "{diff_stdout}");
    assert!(
        !diff_stdout.contains("Would fix"),
        "stdout must stay pure unified diff:\n{diff_stdout}"
    );
    assert!(
        diff_stderr.contains("Would fix 5 issue(s):\n"),
        "{diff_stderr}"
    );
    let pos_pandas = diff_stderr
        .find("2  pandas/apply-pd-series")
        .expect("pandas count 2");
    let pos_arch = diff_stderr
        .find("1  arch/reindex-is-default")
        .expect("arch count 1");
    let pos_pymc = diff_stderr
        .find("1  pymc/removed-sd-parameter")
        .expect("pymc count 1");
    let pos_python = diff_stderr
        .find("1  python/import-alias")
        .expect("python count 1");
    assert!(
        pos_pandas < pos_arch && pos_arch < pos_pymc && pos_pymc < pos_python,
        "expected count desc then rule ID asc:\n{diff_stderr}"
    );
    assert_eq!(
        fs::read_to_string(&diff_file).expect("read diff_file"),
        SHOW_FIXES_SOURCE
    );

    let pretty_show = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "pymc/removed-sd-parameter,arch/reindex-is-default",
            "--format",
            "pretty",
            "--show-fixes",
        ])
        .arg(&diff_file)
        .output()
        .expect("run pretty --show-fixes");
    assert_eq!(pretty_show.status.code(), Some(1));
    let pretty_stdout = String::from_utf8_lossy(&pretty_show.stdout);
    assert!(
        pretty_stdout.contains("help: safe autofix")
            && pretty_stdout.contains("sigma=1")
            && pretty_stdout.contains("help: unsafe autofix"),
        "expected suggested fix patches in pretty output:\n{pretty_stdout}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn show_fixes_with_fix_preserves_structured_stdout() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-show-fixes-fix-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let json_fix_file = tmp.join("json_fix.py");
    fs::write(&json_fix_file, SHOW_FIXES_SOURCE).expect("write json_fix.py");
    let json_fix = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--fix",
            "--show-fixes",
            "--format",
            "json",
        ])
        .arg(&json_fix_file)
        .output()
        .expect("run json --fix --show-fixes");
    assert_eq!(json_fix.status.code(), Some(1));
    let json_items: serde_json::Value = serde_json::from_slice(&json_fix.stdout)
        .expect("stdout must remain valid JSON with --show-fixes");
    assert_eq!(json_items.as_array().map(Vec::len), Some(3));
    let json_stderr = String::from_utf8_lossy(&json_fix.stderr);
    assert!(
        json_stderr.contains("Fixed 2 issue(s):\n")
            && json_stderr.contains("1  pymc/removed-sd-parameter")
            && json_stderr.contains("1  python/import-alias"),
        "{json_stderr}"
    );

    let gh_fix_file = tmp.join("gh_fix.py");
    fs::write(&gh_fix_file, SHOW_FIXES_SOURCE).expect("write gh_fix.py");
    let gh_fix = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            MULTIPASS_SELECTOR,
            "--fix",
            "--show-fixes",
            "--format",
            "github",
        ])
        .arg(&gh_fix_file)
        .output()
        .expect("run github --fix --show-fixes");
    assert_eq!(gh_fix.status.code(), Some(1));
    let gh_stdout = String::from_utf8_lossy(&gh_fix.stdout);
    assert!(
        gh_stdout.lines().all(|line| line.starts_with("::")),
        "github stdout must contain only workflow commands:\n{gh_stdout}"
    );
    let gh_stderr = String::from_utf8_lossy(&gh_fix.stderr);
    assert!(gh_stderr.contains("Fixed 2 issue(s):\n"), "{gh_stderr}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn json_format_exposes_structured_fix_metadata_for_utf8_and_multiline_edits() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-json-edits-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let source = "\
import pymc as pm
import pandas as pd
from pandas import Series

def run(df):
    label = \"café\"; _ = pm.Normal(\"x\", mu=0, sd=1)
    a = df[\"pair\"].apply(
        pd.Series
    )
    b = df[\"other\"].apply(Series)
    return label, a, b
";
    let target = tmp.join("edits.py");
    fs::write(&target, source).expect("write edits.py");

    let out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "pymc/removed-sd-parameter,pandas/apply-pd-series",
            "--format",
            "json",
        ])
        .arg(&target)
        .output()
        .expect("run json check");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        out.stderr.is_empty(),
        "json format without --show-fixes must keep stderr empty: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let items = parsed.as_array().expect("json array");
    assert_eq!(items.len(), 3, "{parsed}");

    let pymc_item = &items[0];
    assert_eq!(pymc_item["kind"], "diagnostic");
    assert_eq!(pymc_item["rule"], "pymc/removed-sd-parameter");
    assert_eq!(pymc_item["fixable"], true);
    let pymc_fix = &pymc_item["fix"];
    assert_eq!(pymc_fix["applicability"], "safe");
    let pymc_edits = pymc_fix["edits"].as_array().expect("pymc edits");
    assert_eq!(pymc_edits.len(), 1);
    let e0 = &pymc_edits[0];
    let e0_start = usize::try_from(e0["start"].as_u64().expect("start")).expect("usize");
    let e0_end = usize::try_from(e0["end"].as_u64().expect("end")).expect("usize");
    assert_eq!(&source[e0_start..e0_end], "sd");
    assert_eq!(e0["content"], "sigma");
    assert_eq!(e0["location"]["line"], 6);
    assert_eq!(e0["location"]["column"], 46);
    assert_eq!(e0["end_location"]["line"], 6);
    assert_eq!(e0["end_location"]["column"], 48);

    let pandas_fixable = &items[1];
    assert_eq!(pandas_fixable["rule"], "pandas/apply-pd-series");
    assert_eq!(pandas_fixable["fixable"], true);
    assert_eq!(pandas_fixable["fix"]["applicability"], "unsafe");
    let p_edits = pandas_fixable["fix"]["edits"]
        .as_array()
        .expect("pandas edits");
    assert_eq!(p_edits.len(), 1);
    let pe = &p_edits[0];
    assert_eq!(pe["location"]["line"], 7);
    assert_eq!(pe["end_location"]["line"], 9);
    let pe_start = usize::try_from(pe["start"].as_u64().expect("start")).expect("usize");
    let pe_end = usize::try_from(pe["end"].as_u64().expect("end")).expect("usize");
    let pe_content = pe["content"].as_str().expect("content");
    assert!(pe_content.contains("pd.DataFrame("), "{pe_content}");

    // Programmatically apply both JSON edits (reverse offset order) and verify valid Python.
    let mut patched = source.to_string();
    let mut raw_edits = vec![(e0_start, e0_end, "sigma"), (pe_start, pe_end, pe_content)];
    raw_edits.sort_by_key(|(s, _, _)| *s);
    for (start, end, content) in raw_edits.into_iter().rev() {
        patched.replace_range(start..end, content);
    }
    let rechecked = xpx::check_source(
        &patched,
        Path::new("patched.py"),
        &xpx::registry::RuleSet::from_selectors(
            &[
                "pymc/removed-sd-parameter".to_string(),
                "pandas/apply-pd-series".to_string(),
            ],
            &[],
        )
        .expect("valid rules"),
    );
    assert!(rechecked.syntax_error.is_none());
    assert_eq!(rechecked.diagnostics.len(), 1);
    assert!(rechecked.diagnostics[0].fix.is_none());

    let non_fixable = &items[2];
    assert_eq!(non_fixable["rule"], "pandas/apply-pd-series");
    assert_eq!(non_fixable["fixable"], false);
    assert!(
        non_fixable.get("fix").is_none(),
        "non-fixable diagnostic must omit `fix`: {non_fixable}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn diff_preview_refreshes_cross_file_references_in_memory_without_writing_disk() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-diff-ref-refresh-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).expect("create src");

    // `a.py` has an inline citation whose unsafe fix creates a `References` section naming Smith.
    // `b.py` defines `smith_rate`. With `citation-outside-references = "info"`,
    // `source-derived-name = "error"`, and `--fail-on error`, `--diff --unsafe-fixes` must
    // refresh project references from `a.py`'s in-memory preview and exit 1 (matching `--fix`),
    // while leaving both files untouched on disk.
    fs::write(
        tmp.join("xpx.toml"),
        r#"
select = ["python/citation-outside-references", "python/source-derived-name"]

[rules]
"python/citation-outside-references" = "info"
"python/source-derived-name" = "error"

[references]
citation-paths = ["src"]
surname-reference-paths = ["src"]
name-paths = ["src"]
"#,
    )
    .expect("write xpx.toml");

    let file_a = tmp.join("src/a.py");
    let file_b = tmp.join("src/b.py");
    let orig_a = "\"\"\"Summary. See Smith (2020).\"\"\"\nx = 1\n";
    let orig_b = "smith_rate = 1\n";
    fs::write(&file_a, orig_a).expect("write a.py");
    fs::write(&file_b, orig_b).expect("write b.py");

    let diff_run = Command::new(bin)
        .args(["check", "--diff", "--unsafe-fixes", "--fail-on", "error"])
        .arg(tmp.join("src"))
        .output()
        .expect("run diff with ref refresh");
    assert_eq!(
        diff_run.status.code(),
        Some(1),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&diff_run.stderr),
        String::from_utf8_lossy(&diff_run.stdout)
    );
    assert_eq!(
        fs::read_to_string(&file_a).expect("read a.py"),
        orig_a,
        "--diff must not modify a.py"
    );
    assert_eq!(
        fs::read_to_string(&file_b).expect("read b.py"),
        orig_b,
        "--diff must not modify b.py"
    );
    assert!(
        String::from_utf8_lossy(&diff_run.stdout).contains("References"),
        "stdout: {}",
        String::from_utf8_lossy(&diff_run.stdout)
    );

    let fix_run = Command::new(bin)
        .args(["check", "--fix", "--unsafe-fixes", "--fail-on", "error"])
        .arg(tmp.join("src"))
        .output()
        .expect("run fix with ref refresh");
    assert_eq!(fix_run.status.code(), Some(1));

    let _ = fs::remove_dir_all(&tmp);
}
