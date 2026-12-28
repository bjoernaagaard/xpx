use std::fs;
use std::path::Path;
use std::process::Command;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn baseline_rule_set() -> RuleSet {
    RuleSet::from_selectors(
        &[
            "arch/reindex-is-default".to_string(),
            "pandas/apply-pd-series".to_string(),
        ],
        &[],
    )
    .expect("baseline rule selectors must be valid")
}

#[test]
fn arch_reindex_is_default_handles_fit_fix_and_unsafe_edits() {
    let source = "\
from arch import arch_model

def run(y):
    am = arch_model(y)
    res = am.fit(disp=\"off\")
    fixed_res = am.fix([0.1, 0.1, 0.8])
    a = res.forecast(horizon=3, reindex=False)
    b = fixed_res.forecast(reindex=False, horizon=3)
    c = res.forecast(horizon=3, reindex=True)
    return a, b, c
";

    let rule_set = baseline_rule_set();
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set);
    assert!(result.syntax_error.is_none());
    let lines: Vec<usize> = result
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![7, 8]);

    // `arch/reindex-is-default` is version-gated (`since: "6.2"`), so safe mode leaves it intact.
    let (safe_out, safe_count) = apply_fixes(source, &result.diagnostics, false);
    assert_eq!(safe_count, 0);
    assert_eq!(safe_out, source);

    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    let after = xpx::check_source(&fixed, Path::new("sample.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn semantic_scoping_blocks_false_positives_across_edge_cases() {
    let cases = [
        // Relative import must not match external arch package
        "from .arch import arch_model\narch_model(y).forecast(reindex=False)\n",
        // Lambda parameter shadows arch model
        "from arch import arch_model\nm = arch_model(y)\nf = lambda m: m.forecast(reindex=False)\n",
        // Comprehension target shadows arch model
        "from arch import arch_model\nm = arch_model(y)\nxs = [m.forecast(reindex=False) for m in other]\n",
        // Closure resolves to enclosing function's non-arch binding, not module scope
        "from arch import arch_model\nm = arch_model(y)\ndef outer():\n    m = other()\n    def inner():\n        return m.forecast(reindex=False)\n",
        // Class body executes immediately before later module import
        "from other import arch_model\nclass C:\n    result = arch_model(y).forecast(reindex=False)\nfrom arch import arch_model\n",
        // `global` reassignment invalidates arch provenance
        "from arch import arch_model\nm = arch_model(y).fit()\ndef change():\n    global m\n    m = Other()\nchange()\nm.forecast(reindex=False)\n",
        // `nonlocal` reassignment invalidates arch provenance
        "from arch import arch_model\ndef outer():\n    m = arch_model(y).fit()\n    def change():\n        nonlocal m\n        m = Other()\n    change()\n    return m.forecast(reindex=False)\n",
        // Conditional competing import must not authorize safe fix
        "from other import arch_model\nif False:\n    from arch import arch_model\narch_model(y).forecast(reindex=False)\n",
        // Loop-carried local read before local assignment shadows outer module binding
        "from arch import arch_model\nm = arch_model(y)\ndef f(items):\n    for i, item in enumerate(items):\n        if i > 0:\n            m.forecast(horizon=3, reindex=False)\n        m = other(item)\n",
        // Loop-carried local read inside a comprehension shadows outer module binding
        "from arch import arch_model\nres = arch_model(y).fit()\ndef f(z):\n    for i in z:\n        if i:\n            _ = [res.forecast(reindex=False) for _ in z]\n        res = other()\n",
        // Recursive RHS resolution evaluates in the assignment's owning scope, not caller's scope
        "from arch import arch_model\nmodel = Other()\nresult = model.fit()\ndef run():\n    model = arch_model(y)\n    return result.forecast(reindex=False)\n",
        // Recursive RHS lookup in a class body also respects sequential execution order
        "from arch import arch_model\nm = Other()\nclass C:\n    alias = m\n    alias.forecast(reindex=False)\n    m = arch_model(y)\n",
        // Class body executes sequentially; reference before later class attribute resolves to outer binding
        "from arch import arch_model\nm = Other()\nclass C:\n    xs = [x for x in m.forecast(reindex=False)]\n    m = arch_model(y)\n",
        // Comprehension inside a class body skips enclosing class attributes in Python
        "from arch import arch_model\nm = Other()\nclass C:\n    m = arch_model([1, 2, 3])\n    xs = [m.forecast(reindex=False) for _ in range(1)]\n",
        // Star import can overwrite earlier imported alias
        "from arch import arch_model as cast\nfrom typing import *\nvalue = cast(object, Other()).forecast(reindex=False)\n",
        // Deferred lambda comprehension does not panic when building/resolving bindings
        "from arch import arch_model\nf = lambda xs: [x.forecast(reindex=False) for x in xs]\n",
        // Lambda parameter shadows pandas alias
        "import pandas as pd\ndef f(df):\n    return df['a'].apply(lambda pd: pd.Series(pd))\n",
        // Comprehension target shadows pandas alias
        "import pandas as pd\ndef f(df, xs):\n    return [df['a'].apply(pd.Series) for pd in xs]\n",
    ];

    let rule_set = baseline_rule_set();
    for (idx, src) in cases.iter().enumerate() {
        let result = xpx::check_source(src, Path::new("case.py"), &rule_set);
        assert!(result.syntax_error.is_none(), "case {idx} syntax error");
        assert!(
            result.diagnostics.is_empty(),
            "case {idx} should have 0 diagnostics, got: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn deferred_function_bodies_resolve_later_module_imports() {
    let source = "\
def run(df):
    return df[\"pair\"].apply(pd.Series)

import pandas as pd
";
    let result = xpx::check_source(source, Path::new("late_import.py"), &baseline_rule_set());
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].rule.id, "pandas/apply-pd-series");
}

#[test]
fn pandas_apply_pd_series_preserves_alias_and_guards_unsafe_fixes() {
    let rule_set = baseline_rule_set();
    let aliased = "import pandas as p\ndef f(df):\n    return df[\"pair\"].apply(p.Series)\n";
    let res = xpx::check_source(aliased, Path::new("aliased.py"), &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(aliased, &res.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("p.DataFrame("));

    let direct = "from pandas import Series\ndef f(df):\n    return df[\"pair\"].apply(Series)\n";
    let res2 = xpx::check_source(direct, Path::new("direct.py"), &rule_set);
    assert_eq!(res2.diagnostics.len(), 1);
    assert!(res2.diagnostics[0].fix.is_none());

    let side_effect =
        "import pandas as pd\ndef f(frames):\n    return next(frames)[\"pair\"].apply(pd.Series)\n";
    let res3 = xpx::check_source(side_effect, Path::new("se.py"), &rule_set);
    assert_eq!(res3.diagnostics.len(), 1);
    assert!(
        res3.diagnostics[0].fix.is_none(),
        "side-effecting receiver must not be duplicated by autofix"
    );
}

#[test]
fn cli_json_output_exit_codes_and_error_resilience() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-cli-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let clean = tmp.join("clean.py");
    fs::write(&clean, "x = 1\n").expect("write clean");

    // Clean JSON output must be valid `[]` with exit code 0.
    let out = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&clean)
        .output()
        .expect("run xpx");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[]");

    // Unknown --select must fail with operational exit code 2.
    let bad_sel = Command::new(bin)
        .args(["check", "--select", "does-not-exist"])
        .arg(&clean)
        .output()
        .expect("run xpx");
    assert_eq!(bad_sel.status.code(), Some(2));

    // Missing path alongside valid file still emits valid JSON and checks readable siblings.
    let missing = tmp.join("does-not-exist.py");
    let partial = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&missing)
        .arg(&clean)
        .output()
        .expect("run xpx");
    assert_eq!(partial.status.code(), Some(2));
    let parsed_partial: serde_json::Value =
        serde_json::from_slice(&partial.stdout).expect("valid json output");
    assert_eq!(parsed_partial[0]["kind"], "io-error");

    // Non-UTF-8 file must not abort checking valid sibling files; returns exit code 2.
    let bad_utf8 = tmp.join("latin1.py");
    fs::write(&bad_utf8, [0xff, 0xfe, b'\n']).expect("write invalid utf8");
    let mixed = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&tmp)
        .output()
        .expect("run xpx");
    assert_eq!(mixed.status.code(), Some(2));
    let parsed: serde_json::Value =
        serde_json::from_slice(&mixed.stdout).expect("valid json output");
    assert_eq!(parsed.as_array().map(Vec::len), Some(1));
    assert_eq!(parsed[0]["kind"], "io-error");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_readme_commands_and_flags_work_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-format-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let sample = tmp.join("sample.py");
    fs::write(
        &sample,
        "from arch import arch_model\nimport pandas as pd\n\ndef run(y, df):\n    _ = df[\"a\"].apply(pd.Series)\n    return arch_model(y).fit().forecast(horizon=3, reindex=False)\n",
    )
    .expect("write sample");

    let concise = Command::new(bin)
        .args([
            "check",
            "--select",
            "arch/reindex-is-default",
            "--format",
            "concise",
        ])
        .arg(&sample)
        .output()
        .expect("run concise");
    assert_eq!(concise.status.code(), Some(1));
    let concise_out = String::from_utf8_lossy(&concise.stdout);
    assert!(concise_out.contains("[arch/reindex-is-default]"));

    let compact = Command::new(bin)
        .args([
            "check",
            "--select",
            "arch/reindex-is-default",
            "--format",
            "compact",
        ])
        .arg(&sample)
        .output()
        .expect("run compact alias");
    assert_eq!(compact.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&compact.stdout), concise_out);

    // Comma-delimited `--select` and `--ignore` work together (`pandas` survives while `arch` is ignored).
    let ignored = Command::new(bin)
        .args([
            "check",
            "--select",
            "arch,pandas",
            "--ignore",
            "arch/reindex-is-default",
            "--format",
            "concise",
        ])
        .arg(&sample)
        .output()
        .expect("run ignore");
    assert_eq!(ignored.status.code(), Some(1));
    let ignored_out = String::from_utf8_lossy(&ignored.stdout);
    assert!(!ignored_out.contains("[arch/reindex-is-default]"));
    assert!(ignored_out.contains("[pandas/apply-pd-series]"));

    let rules_out = Command::new(bin).arg("rules").output().expect("run rules");
    assert_eq!(rules_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&rules_out.stdout).contains("arch/reindex-is-default"));

    // `--fix` leaves unsafe fixes untouched; `--fix --unsafe-fixes` applies and clears them.
    let safe_fix = Command::new(bin)
        .args(["check", "--select", "arch/reindex-is-default", "--fix"])
        .arg(&sample)
        .output()
        .expect("run safe fix");
    assert_eq!(safe_fix.status.code(), Some(1));
    assert!(
        fs::read_to_string(&sample)
            .expect("read after safe fix")
            .contains("reindex=False")
    );

    let unsafe_fix = Command::new(bin)
        .args([
            "check",
            "--select",
            "arch/reindex-is-default",
            "--fix",
            "--unsafe-fixes",
        ])
        .arg(&sample)
        .output()
        .expect("run unsafe fix");
    assert_eq!(unsafe_fix.status.code(), Some(0));
    assert!(
        !fs::read_to_string(&sample)
            .expect("read fixed")
            .contains("reindex=False")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn python_import_alias_preserves_pyi_stub_reexports() {
    let rule_set =
        RuleSet::from_selectors(&["python/import-alias".to_string()], &[]).expect("valid selector");
    let stub = "\
import typing as typing
from lib import Foo as Foo
from .sub import Bar as Bar
";

    for stub_name in ["pkg.pyi", "__init__.pyi", "UPPER.PYI"] {
        let res = xpx::check_source(stub, Path::new(stub_name), &rule_set);
        assert!(res.syntax_error.is_none());
        assert!(
            res.diagnostics.is_empty(),
            "{stub_name} must preserve PEP 484 explicit re-exports, got: {:?}",
            res.diagnostics
        );
    }

    // Regular `.py` modules still flag and fix redundant same-name aliases.
    let regular = xpx::check_source(stub, Path::new("module.py"), &rule_set);
    assert_eq!(regular.diagnostics.len(), 3);
    let (fixed, count) = apply_fixes(stub, &regular.diagnostics, false);
    assert_eq!(count, 3);
    assert_eq!(
        fixed,
        "import typing\nfrom lib import Foo\nfrom .sub import Bar\n"
    );
}

#[test]
fn version_gated_downgrades_require_unsafe_fixes() {
    // Version-dependent replacements must NOT apply under default `--fix` (`include_unsafe=false`).
    let unsafe_cases = [
        (
            "arch/removed-in-arch",
            "from arch import arch_model\nres = arch_model(y).fit()\nres.hedgehog_plot(type=\"mean\")\n",
            1,
        ),
        (
            "category_encoders/deprecated-in-category-encoders",
            "import category_encoders as ce\nhasher = ce.HashingEncoder(max_sample=1000)\n",
            1,
        ),
        (
            "numpy/removed-in-numpy-2",
            "import numpy as np\nerr = np.AxisError\ny = np.trapz(a)\nz = np.quantile(a, 0.5, interpolation='linear')\n",
            3,
        ),
        (
            "sklego/removed-in-sklego",
            "from sklego.datasets import load_arrests\ndf = load_arrests(give_pandas=True)\n",
            1,
        ),
        (
            "mapie/removed-in-mapie",
            "from mapie._typing import ArrayLike, NDArray\n",
            1,
        ),
    ];

    for (selector, src, expected_fixes) in unsafe_cases {
        let rules = RuleSet::from_selectors(&[selector.to_string()], &[]).expect("valid selector");
        let res = xpx::check_source(src, Path::new("sample.py"), &rules);
        assert_eq!(
            res.diagnostics.len(),
            expected_fixes,
            "{selector} diagnostic count mismatch"
        );
        let (safe_out, safe_count) = apply_fixes(src, &res.diagnostics, false);
        assert_eq!(
            safe_count, 0,
            "{selector} must not apply version-gated edits in safe mode"
        );
        assert_eq!(safe_out, src);
        let (_, unsafe_count) = apply_fixes(src, &res.diagnostics, true);
        assert_eq!(
            unsafe_count, expected_fixes,
            "{selector} should apply edits under unsafe mode"
        );
    }

    // Genuinely version-independent safe fixes remain Safe.
    let pymc_rules = RuleSet::from_selectors(&["pymc/removed-sd-parameter".to_string()], &[])
        .expect("valid selector");
    let pymc_src = "import pymc as pm\nx = pm.Normal('x', mu=0, sd=1)\n";
    let pymc_res = xpx::check_source(pymc_src, Path::new("m.py"), &pymc_rules);
    let (pymc_fixed, pymc_count) = apply_fixes(pymc_src, &pymc_res.diagnostics, false);
    assert_eq!(pymc_count, 1);
    assert_eq!(
        pymc_fixed,
        "import pymc as pm\nx = pm.Normal('x', mu=0, sigma=1)\n"
    );
}

#[test]
fn cli_rejects_explicit_ipynb_and_keeps_directory_traversal_ignoring_them() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-ipynb-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let run_json = |args: &[&str], paths: &[&Path]| -> (Option<i32>, serde_json::Value) {
        let mut cmd = Command::new(bin);
        cmd.args(["check", "--format", "json"]).args(args);
        for p in paths {
            cmd.arg(p);
        }
        let out = cmd.output().expect("run xpx");
        let parsed = serde_json::from_slice(&out.stdout).expect("valid json output");
        (out.status.code(), parsed)
    };

    let nb_bytes = br#"{"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;
    let nb_lower = tmp.join("sample.ipynb");
    let nb_upper = tmp.join("REPORT.IPYNB");
    fs::write(&nb_lower, nb_bytes).expect("write lowercase ipynb");
    fs::write(&nb_upper, nb_bytes).expect("write uppercase ipynb");

    // Explicit `.ipynb` exits 2 across pretty, concise, and JSON formats; `.IPYNB` matches case-insensitively.
    for format in ["pretty", "concise"] {
        let out = Command::new(bin)
            .args(["check", "--format", format])
            .arg(&nb_lower)
            .output()
            .expect("run xpx on ipynb");
        assert_eq!(out.status.code(), Some(2), "--format {format} must exit 2");
        assert!(String::from_utf8_lossy(&out.stderr).contains(".ipynb"));
    }
    for nb in [&nb_lower, &nb_upper] {
        let (code, items) = run_json(&[], &[nb.as_path()]);
        assert_eq!(code, Some(2));
        assert_eq!(items.as_array().map(Vec::len), Some(1));
        assert_eq!(items[0]["kind"], "io-error");
        assert!(
            items[0]["message"]
                .as_str()
                .is_some_and(|m| m.contains(".ipynb"))
        );
    }

    // `--fix --unsafe-fixes` refuses the notebook without modifying its bytes.
    let fix_nb = Command::new(bin)
        .args(["check", "--fix", "--unsafe-fixes"])
        .arg(&nb_lower)
        .output()
        .expect("run xpx --fix on ipynb");
    assert_eq!(fix_nb.status.code(), Some(2));
    assert_eq!(fs::read(&nb_lower).expect("read notebook"), nb_bytes);

    // Mixed `sample.ipynb valid.py` still checks `valid.py` and exits 2.
    let valid_py = tmp.join("valid.py");
    fs::write(
        &valid_py,
        "from arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n",
    )
    .expect("write valid.py");
    let (mixed_code, mixed_items) = run_json(
        &["--select", "arch/reindex-is-default"],
        &[nb_lower.as_path(), valid_py.as_path()],
    );
    assert_eq!(mixed_code, Some(2));
    let mixed_arr = mixed_items.as_array().expect("json array");
    assert!(mixed_arr.iter().any(|item| item["kind"] == "io-error"));
    assert!(
        mixed_arr
            .iter()
            .any(|item| item["kind"] == "diagnostic" && item["rule"] == "arch/reindex-is-default")
    );

    // Directory traversal ignores `.ipynb` files (invalid Python inside proves it is skipped).
    let clean_dir = tmp.join("dir_only");
    fs::create_dir_all(&clean_dir).expect("create clean_dir");
    fs::write(clean_dir.join("ignored.ipynb"), b"def broken(:\n").expect("write dir ipynb");
    fs::write(clean_dir.join("clean.py"), "x = 1\n").expect("write clean.py");
    let (dir_code, dir_items) = run_json(&[], &[clean_dir.as_path()]);
    assert_eq!(dir_code, Some(0));
    assert_eq!(dir_items.as_array().map(Vec::len), Some(0));

    // Extensionless scripts and `.pyi` stubs passed explicitly are actually analyzed, not skipped.
    let script = tmp.join("myscript");
    let stub = tmp.join("types.pyi");
    let diag_src = "import pymc as pm\nx = pm.Normal('x', mu=0, sd=1)\n";
    fs::write(&script, diag_src).expect("write script");
    fs::write(&stub, diag_src).expect("write stub");
    let (exp_code, exp_items) = run_json(
        &["--select", "pymc/removed-sd-parameter"],
        &[script.as_path(), stub.as_path()],
    );
    assert_eq!(exp_code, Some(1));
    let exp_arr = exp_items.as_array().expect("json array");
    assert_eq!(exp_arr.len(), 2);
    assert!(
        exp_arr
            .iter()
            .any(|i| i["path"] == script.display().to_string())
    );
    assert!(
        exp_arr
            .iter()
            .any(|i| i["path"] == stub.display().to_string())
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_min_severity_and_fail_on_gate_visibility_and_autofix() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-severity-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    // Three rules with distinct severities:
    // - `python/import-alias`: Info (safe fix)
    // - `arch/reindex-is-default`: Warning (unsafe fix)
    // - `pymc/removed-sd-parameter`: Error (safe fix)
    let selector = "python/import-alias,arch/reindex-is-default,pymc/removed-sd-parameter";

    // Advisory-only file (`Info`): default exits 1; `--fail-on warning` prints finding and exits 0
    // across pretty, concise, and JSON formats.
    let info_only = tmp.join("info_only.py");
    fs::write(&info_only, "import typing as typing\n").expect("write info_only.py");

    let default_info = Command::new(bin)
        .args(["check", "--select", selector, "--format", "concise"])
        .arg(&info_only)
        .output()
        .expect("run default on info_only");
    assert_eq!(default_info.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&default_info.stdout).contains("[python/import-alias]"));

    for format in ["pretty", "concise", "json"] {
        let advisory = Command::new(bin)
            .args([
                "check",
                "--select",
                selector,
                "--fail-on",
                "warning",
                "--format",
                format,
            ])
            .arg(&info_only)
            .output()
            .expect("run advisory check");
        assert_eq!(
            advisory.status.code(),
            Some(0),
            "advisory info diagnostic under --fail-on warning ({format}) should exit 0"
        );
        if format == "json" {
            let items: serde_json::Value =
                serde_json::from_slice(&advisory.stdout).expect("valid json");
            assert_eq!(items.as_array().map(Vec::len), Some(1));
            assert_eq!(items[0]["rule"], "python/import-alias");
            assert_eq!(items[0]["severity"], "info");
        } else {
            let stdout = String::from_utf8_lossy(&advisory.stdout);
            assert!(stdout.contains("[python/import-alias]"), "{stdout}");
        }
    }

    // `--min-severity warning` (without `--fail-on`) hides `Info` and exits 0.
    let hidden_info = Command::new(bin)
        .args([
            "check",
            "--select",
            selector,
            "--min-severity",
            "warning",
            "--format",
            "json",
        ])
        .arg(&info_only)
        .output()
        .expect("run min-severity warning");
    assert_eq!(hidden_info.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&hidden_info.stdout).trim(), "[]");

    // Mixed severities under `--min-severity warning --fail-on error --fix`:
    // hidden `Info` is not rewritten, `Error` is fixed, remaining `Warning` exits 0 under `--fail-on error`.
    let mixed = tmp.join("mixed.py");
    let mixed_src = "\
import typing as typing
from arch import arch_model
import pymc as pm

def run(y):
    _ = pm.Normal('x', mu=0, sd=1)
    return arch_model(y).fit().forecast(horizon=3, reindex=False)
";
    fs::write(&mixed, mixed_src).expect("write mixed.py");

    let post_fix = Command::new(bin)
        .args([
            "check",
            "--select",
            selector,
            "--min-severity",
            "warning",
            "--fail-on",
            "error",
            "--fix",
            "--format",
            "json",
        ])
        .arg(&mixed)
        .output()
        .expect("run post-fix fail-on error");
    assert_eq!(
        post_fix.status.code(),
        Some(0),
        "remaining warning should exit 0 under --fail-on error after safe error fix"
    );
    let post_fix_items: serde_json::Value =
        serde_json::from_slice(&post_fix.stdout).expect("valid post-fix json");
    assert_eq!(post_fix_items.as_array().map(Vec::len), Some(1));
    assert_eq!(post_fix_items[0]["rule"], "arch/reindex-is-default");
    assert_eq!(post_fix_items[0]["severity"], "warning");

    let updated_mixed = fs::read_to_string(&mixed).expect("read mixed.py after fix");
    assert!(
        updated_mixed.contains("import typing as typing"),
        "hidden info diagnostic must not be rewritten under --min-severity warning --fix"
    );
    assert!(
        updated_mixed.contains("sigma=1"),
        "visible error diagnostic must be rewritten under --fix"
    );

    // Re-running with `--min-severity warning` (default `--fail-on` = warning) fails on the remaining warning.
    let warn_fail = Command::new(bin)
        .args(["check", "--select", selector, "--min-severity", "warning"])
        .arg(&mixed)
        .output()
        .expect("run min-severity warning on remaining warning");
    assert_eq!(warn_fail.status.code(), Some(1));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_exit_zero_error_precedence_and_threshold_validation() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-exit-zero-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    // `--exit-zero` and `--fail-on never` emit findings and exit 0 even for `Error` diagnostics.
    let err_file = tmp.join("err.py");
    fs::write(
        &err_file,
        "import pymc as pm\nx = pm.Normal('x', mu=0, sd=1)\n",
    )
    .expect("write err.py");

    for flag in [vec!["--exit-zero"], vec!["--fail-on", "never"]] {
        let out = Command::new(bin)
            .args([
                "check",
                "--select",
                "pymc/removed-sd-parameter",
                "--format",
                "concise",
            ])
            .args(&flag)
            .arg(&err_file)
            .output()
            .expect("run exit-zero / fail-on never");
        assert_eq!(out.status.code(), Some(0));
        assert!(String::from_utf8_lossy(&out.stdout).contains("[pymc/removed-sd-parameter]"));
    }

    // Syntax errors always display and exit 1, even under `--exit-zero` / `--fail-on never`.
    let syntax_err = tmp.join("broken.py");
    fs::write(&syntax_err, "def broken(:\n    pass\n").expect("write broken.py");
    for extra in [
        vec!["--exit-zero"],
        vec!["--fail-on", "never"],
        vec!["--min-severity", "error", "--fail-on", "never"],
    ] {
        let out = Command::new(bin)
            .args(["check", "--format", "json"])
            .args(&extra)
            .arg(&syntax_err)
            .output()
            .expect("run on syntax error");
        assert_eq!(out.status.code(), Some(1));
        let items: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("valid syntax json");
        assert_eq!(items[0]["kind"], "syntax-error");
    }

    // IO errors always exit 2, even under `--exit-zero`.
    let missing = tmp.join("missing.py");
    let io_out = Command::new(bin)
        .args(["check", "--exit-zero", "--format", "json"])
        .arg(&missing)
        .output()
        .expect("run on missing file");
    assert_eq!(io_out.status.code(), Some(2));
    let io_items: serde_json::Value = serde_json::from_slice(&io_out.stdout).expect("valid json");
    assert_eq!(io_items[0]["kind"], "io-error");

    // Invalid `--fail-on` below `--min-severity` and conflicting `--exit-zero` exit 2.
    for invalid_args in [
        vec!["--min-severity", "error", "--fail-on", "warning"],
        vec!["--min-severity", "warning", "--fail-on", "info"],
        vec!["--min-severity", "info", "--fail-on", "hint"],
        vec!["--exit-zero", "--fail-on", "warning"],
        vec!["--exit-zero", "--fail-on", "never"],
    ] {
        let out = Command::new(bin)
            .arg("check")
            .args(&invalid_args)
            .arg(&err_file)
            .output()
            .expect("run invalid cli combo");
        assert_eq!(
            out.status.code(),
            Some(2),
            "invalid args {invalid_args:?} must exit 2"
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_config_discovery_precedence_and_unknown_key_errors() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-config-disc-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let nested = tmp.join("pkg/sub");
    fs::create_dir_all(&nested).expect("create nested dir");

    // `pkg/pyproject.toml` has no `[tool.xpx]` (and only `[tool.xpd]`), so discovery skips it
    // and finds root `pyproject.toml` with `[tool.xpx]`.
    fs::write(
        tmp.join("pkg/pyproject.toml"),
        "[project]\nname = \"demo\"\n[tool.xpd]\nselect = [\"pandas\"]\n",
    )
    .expect("write nested pyproject");
    fs::write(
        tmp.join("pyproject.toml"),
        "[tool.xpx]\nselect = [\"python/import-alias\"]\nformat = \"json\"\nfail-on = \"warning\"\npython-version = \"3.12\"\npython = \".venv/bin/python\"\n",
    )
    .expect("write root pyproject");

    let target = nested.join("mod.py");
    fs::write(
        &target,
        "import typing as typing\nfrom arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n",
    )
    .expect("write target");

    // Discovers root `pyproject.toml`: selects only `python/import-alias` (info), emits JSON, exits 0 due to `fail-on = "warning"`.
    let pyproj_run = Command::new(bin)
        .args(["check"])
        .arg(&target)
        .output()
        .expect("run pyproject discovery");
    assert_eq!(pyproj_run.status.code(), Some(0));
    let items: serde_json::Value =
        serde_json::from_slice(&pyproj_run.stdout).expect("valid json from pyproject format");
    assert_eq!(items.as_array().map(Vec::len), Some(1));
    assert_eq!(items[0]["rule"], "python/import-alias");

    // CLI `--fail-on info` overrides config `fail-on = "warning"`.
    let cli_override = Command::new(bin)
        .args(["check", "--fail-on", "info"])
        .arg(&target)
        .output()
        .expect("run cli override");
    assert_eq!(cli_override.status.code(), Some(1));

    // CLI `--min-severity error` clamps a lower inherited config `fail-on = "warning"` instead of erroring.
    let cli_stricter_min = Command::new(bin)
        .args(["check", "--min-severity", "error"])
        .arg(&target)
        .output()
        .expect("run cli --min-severity error against config fail-on warning");
    assert_eq!(cli_stricter_min.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&cli_stricter_min.stdout).trim(),
        "[]"
    );

    // Adding `xpx.toml` in the same directory takes precedence over `pyproject.toml`.
    fs::write(
        tmp.join("xpx.toml"),
        "select = [\"arch/reindex-is-default\"]\nformat = \"json\"\nunsafe-fixes = true\n",
    )
    .expect("write xpx.toml");
    let xpx_run = Command::new(bin)
        .args(["check"])
        .arg(&target)
        .output()
        .expect("run xpx.toml precedence");
    assert_eq!(xpx_run.status.code(), Some(1));
    let xpx_items: serde_json::Value =
        serde_json::from_slice(&xpx_run.stdout).expect("valid json from xpx.toml");
    assert_eq!(xpx_items.as_array().map(Vec::len), Some(1));
    assert_eq!(xpx_items[0]["rule"], "arch/reindex-is-default");

    // `--no-config` ignores both `xpx.toml` (`select = ["arch/reindex-is-default"]`) and `pyproject.toml`,
    // so both `python/import-alias` and `arch/reindex-is-default` are reported without `--select`.
    let no_cfg = Command::new(bin)
        .args(["check", "--no-config", "--format", "json"])
        .arg(&target)
        .output()
        .expect("run --no-config");
    assert_eq!(no_cfg.status.code(), Some(1));
    let no_cfg_items: serde_json::Value =
        serde_json::from_slice(&no_cfg.stdout).expect("valid json");
    let no_cfg_rules: Vec<&str> = no_cfg_items
        .as_array()
        .expect("json array")
        .iter()
        .filter_map(|v| v["rule"].as_str())
        .collect();
    assert!(
        no_cfg_rules.contains(&"python/import-alias"),
        "{no_cfg_rules:?}"
    );
    assert!(
        no_cfg_rules.contains(&"arch/reindex-is-default"),
        "{no_cfg_rules:?}"
    );

    // `--config <PATH>` loads an explicit config file (here `pyproject.toml`, bypassing `xpx.toml`).
    let explicit_cfg = Command::new(bin)
        .args(["check", "--config"])
        .arg(tmp.join("pyproject.toml"))
        .arg(&target)
        .output()
        .expect("run --config");
    assert_eq!(explicit_cfg.status.code(), Some(0));
    let explicit_items: serde_json::Value =
        serde_json::from_slice(&explicit_cfg.stdout).expect("valid json");
    assert_eq!(explicit_items[0]["rule"], "python/import-alias");

    // `unsafe-fixes = true` in `xpx.toml` activates unsafe autofixes when `--fix` is passed.
    let fix_run = Command::new(bin)
        .args(["check", "--fix"])
        .arg(&target)
        .output()
        .expect("run --fix with config unsafe-fixes");
    assert_eq!(fix_run.status.code(), Some(0));
    assert!(
        !fs::read_to_string(&target)
            .expect("read fixed target")
            .contains("reindex=False")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_config_rejects_unknown_keys_and_missing_pyproject_table_with_exit_2() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-config-err-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let target = tmp.join("mod.py");
    fs::write(&target, "x = 1\n").expect("write target");

    // Explicit `--config` pointing at a `pyproject.toml` without `[tool.xpx]` exits 2.
    let no_xpx = tmp.join("pyproject.toml");
    fs::write(
        &no_xpx,
        "[project]\nname = \"demo\"\n[tool.xpd]\nselect = [\"pandas\"]\n",
    )
    .expect("write pyproject without [tool.xpx]");
    let missing_table = Command::new(bin)
        .args(["check", "--config"])
        .arg(&no_xpx)
        .arg(&target)
        .output()
        .expect("run --config without [tool.xpx]");
    assert_eq!(missing_table.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing_table.stderr).contains("[tool.xpx]"));

    // Unknown key in `xpx.toml` exits 2 and reports the file path and key name.
    let bad_cfg = tmp.join("bad_xpx.toml");
    fs::write(&bad_cfg, "unknown-option = true\n").expect("write bad config");
    let bad_out = Command::new(bin)
        .args(["check", "--config"])
        .arg(&bad_cfg)
        .arg(&target)
        .output()
        .expect("run unknown key");
    assert_eq!(bad_out.status.code(), Some(2));
    let bad_stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(bad_stderr.contains("bad_xpx.toml"), "{bad_stderr}");
    assert!(bad_stderr.contains("unknown-option"), "{bad_stderr}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_per_file_ignores_severity_overrides_and_excludes() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-config-rules-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).expect("create src");
    fs::create_dir_all(tmp.join("tests/nested")).expect("create tests/nested");
    fs::create_dir_all(tmp.join("build")).expect("create build");
    fs::create_dir_all(tmp.join("generated")).expect("create generated");

    // Promote `python/import-alias` (normally Info) -> Error, demote `arch/reindex-is-default` (normally Warning) -> Info.
    // Ignore `python/import-alias` in `tests/**` and in `__init__.py` anywhere.
    // `extend-exclude = ["generated"]` keeps default `build` excluded while also excluding `generated`.
    fs::write(
        tmp.join("xpx.toml"),
        r#"
select = ["python/import-alias", "arch/reindex-is-default"]
format = "json"
min-severity = "warning"
fail-on = "error"
extend-exclude = ["generated"]

[per-file-ignores]
"tests/**" = ["python/import-alias"]
"__init__.py" = ["python/import-alias"]

[rules]
"python/import-alias" = "error"
"arch/reindex-is-default" = "info"
"#,
    )
    .expect("write xpx.toml");

    let sample = "import typing as typing\nfrom arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n";
    fs::write(tmp.join("src/app.py"), sample).expect("write src/app.py");
    fs::write(tmp.join("src/__init__.py"), sample).expect("write src/__init__.py");
    fs::write(tmp.join("tests/nested/test_app.py"), sample).expect("write test_app.py");
    fs::write(tmp.join("build/out.py"), sample).expect("write build/out.py");
    fs::write(tmp.join("generated/gen.py"), sample).expect("write generated/gen.py");

    let out = Command::new(bin)
        .args(["check"])
        .arg(&tmp)
        .output()
        .expect("run xpx check");
    // Only `src/app.py` reports `python/import-alias` promoted to `error` (triggering exit 1).
    // `arch/reindex-is-default` was demoted to `info`, so `min-severity = "warning"` hides it.
    // `src/__init__.py` and `tests/nested/test_app.py` are silenced by `per-file-ignores`.
    // `build/out.py` (default exclude) and `generated/gen.py` (extend-exclude) are skipped.
    assert_eq!(out.status.code(), Some(1));
    let items: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let arr = items.as_array().expect("json array");
    assert_eq!(arr.len(), 1, "unexpected diagnostics: {items}");
    assert_eq!(arr[0]["rule"], "python/import-alias");
    assert_eq!(arr[0]["severity"], "error");
    assert!(
        arr[0]["path"]
            .as_str()
            .is_some_and(|p| Path::new(p).ends_with("src/app.py")),
        "unexpected path: {}",
        arr[0]["path"]
    );

    // Setting `exclude = ["generated"]` replaces default excludes, so `build/out.py` is now checked.
    fs::write(
        tmp.join("xpx.toml"),
        r#"
select = ["python/import-alias"]
format = "json"
exclude = ["generated"]

[per-file-ignores]
"tests/**" = ["python/import-alias"]
"__init__.py" = ["python/import-alias"]
"#,
    )
    .expect("rewrite xpx.toml with explicit exclude");
    let out_custom_exclude = Command::new(bin)
        .args(["check"])
        .arg(&tmp)
        .output()
        .expect("run xpx with custom exclude");
    assert_eq!(out_custom_exclude.status.code(), Some(1));
    let items2: serde_json::Value =
        serde_json::from_slice(&out_custom_exclude.stdout).expect("valid json");
    let paths: Vec<&str> = items2
        .as_array()
        .expect("json array")
        .iter()
        .filter_map(|v| v["path"].as_str())
        .collect();
    assert_eq!(
        paths.len(),
        2,
        "expected src/app.py and build/out.py: {paths:?}"
    );
    assert!(paths.iter().any(|p| Path::new(p).ends_with("src/app.py")));
    assert!(paths.iter().any(|p| Path::new(p).ends_with("build/out.py")));

    // Explicitly checking a directory named `build` under `--no-config` still checks its files.
    let explicit_build = Command::new(bin)
        .current_dir(&tmp)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "json",
            "build",
        ])
        .output()
        .expect("run xpx check --no-config build");
    assert_eq!(explicit_build.status.code(), Some(1));
    let build_items: serde_json::Value =
        serde_json::from_slice(&explicit_build.stdout).expect("valid json");
    assert_eq!(build_items.as_array().map(Vec::len), Some(1));
    assert_eq!(build_items[0]["rule"], "python/import-alias");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_citation_outside_references_gated_by_citation_paths() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-citation-gate-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).expect("create src");
    fs::create_dir_all(tmp.join("src2")).expect("create src2");
    fs::create_dir_all(tmp.join("tests")).expect("create tests");

    let citation_src = "\"\"\"Follows Smith et al. (2020).\"\"\"\n";
    fs::write(tmp.join("src/model.py"), citation_src).expect("write src/model.py");
    fs::write(tmp.join("src2/other.py"), citation_src).expect("write src2/other.py");
    fs::write(tmp.join("tests/test_model.py"), citation_src).expect("write tests/test_model.py");

    // Unconfigured: `python/citation-outside-references` stays completely silent even when explicitly selected.
    let unconfigured = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/citation-outside-references",
            "--format",
            "json",
        ])
        .arg(&tmp)
        .output()
        .expect("run unconfigured citation check");
    assert_eq!(unconfigured.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&unconfigured.stdout).trim(), "[]");

    // Configured with `citation-paths = ["src"]`: only `src/model.py` fires (not `src2/other.py` or `tests/test_model.py`).
    fs::write(
        tmp.join("pyproject.toml"),
        "[tool.xpx]\nselect = [\"python/citation-outside-references\"]\nformat = \"json\"\n\n[tool.xpx.references]\ncitation-paths = [\"src\"]\n",
    )
    .expect("write pyproject.toml");

    let configured = Command::new(bin)
        .args(["check"])
        .arg(&tmp)
        .output()
        .expect("run configured citation check");
    assert_eq!(configured.status.code(), Some(1));
    let items: serde_json::Value = serde_json::from_slice(&configured.stdout).expect("valid json");
    let arr = items.as_array().expect("json array");
    assert_eq!(arr.len(), 1, "expected only src/model.py: {items}");
    assert_eq!(arr[0]["rule"], "python/citation-outside-references");
    assert!(
        arr[0]["path"]
            .as_str()
            .is_some_and(|p| Path::new(p).ends_with("src/model.py")),
        "unexpected path: {}",
        arr[0]["path"]
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_inline_suppressions_respect_fix_min_severity_and_fail_on() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-suppression-cli-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    // Suppressed line must stay untouched under `--fix --unsafe-fixes`; unsuppressed line is fixed.
    let fix_file = tmp.join("fix_case.py");
    fs::write(
        &fix_file,
        "from arch import arch_model\n\ndef run(y):\n    res = arch_model(y).fit()\n    a = res.forecast(horizon=3, reindex=False)  # xpx: ignore[arch/reindex-is-default] -- pinned\n    b = res.forecast(horizon=3, reindex=False)\n    return a, b\n",
    )
    .expect("write fix_case.py");

    let fix_out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "arch/reindex-is-default",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ])
        .arg(&fix_file)
        .output()
        .expect("run --fix with suppression");
    assert_eq!(fix_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&fix_out.stdout).trim(), "[]");
    let after = fs::read_to_string(&fix_file).expect("read after fix");
    assert!(
        after.contains("a = res.forecast(horizon=3, reindex=False)  # xpx: ignore[arch/reindex-is-default] -- pinned"),
        "suppressed line must not be modified: {after}"
    );
    assert!(
        after.contains("b = res.forecast(horizon=3)\n"),
        "unsuppressed line should be fixed: {after}"
    );

    // Unused and unknown suppressions interact with `--min-severity` and `--fail-on`.
    let meta_file = tmp.join("meta_case.py");
    fs::write(
        &meta_file,
        "import typing as typing  # xpx: ignore[python/import-alias]\nx = 1  # xpx: ignore[python/import-alias]\ny = 2  # xpx: ignore[unknown/rule]\n",
    )
    .expect("write meta_case.py");

    // Even under `--min-severity warning`, line 1's suppression for Info-level `python/import-alias`
    // is consumed before severity filtering (not falsely reported unused), while line 2 (unused)
    // and line 3 (unknown) are both Warning diagnostics.
    let warn_run = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--min-severity",
            "warning",
            "--fail-on",
            "warning",
            "--format",
            "json",
        ])
        .arg(&meta_file)
        .output()
        .expect("run min-severity warning");
    assert_eq!(warn_run.status.code(), Some(1));
    let items: serde_json::Value = serde_json::from_slice(&warn_run.stdout).expect("valid json");
    let arr = items.as_array().expect("json array");
    assert_eq!(arr.len(), 2, "expected unused + invalid: {items}");
    assert_eq!(arr[0]["rule"], "xpx/unused-suppression");
    assert_eq!(arr[0]["pack"], "xpx");
    assert_eq!(arr[0]["line"], 2);
    assert_eq!(arr[1]["rule"], "xpx/invalid-suppression");
    assert_eq!(arr[1]["pack"], "xpx");
    assert_eq!(arr[1]["line"], 3);

    // Under `--fail-on error`, Warning meta-diagnostics are reported but exit code is 0.
    let fail_err = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--min-severity",
            "warning",
            "--fail-on",
            "error",
            "--format",
            "json",
        ])
        .arg(&meta_file)
        .output()
        .expect("run fail-on error");
    assert_eq!(fail_err.status.code(), Some(0));
    let items_err: serde_json::Value =
        serde_json::from_slice(&fail_err.stdout).expect("valid json");
    assert_eq!(items_err.as_array().map(Vec::len), Some(2));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_source_derived_name_collects_project_references_for_single_file_check() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-refs-project-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).expect("create src");
    fs::create_dir_all(tmp.join("other")).expect("create other");
    fs::create_dir_all(tmp.join("papers/webel2025study")).expect("create webel2025study");
    fs::create_dir_all(tmp.join("papers/kim2025short")).expect("create kim2025short");
    fs::create_dir_all(tmp.join("papers/Webel2025Upper")).expect("create upper");
    fs::write(tmp.join("papers/smith2025file.txt"), "not a dir").expect("write file");

    fs::write(
        tmp.join("pyproject.toml"),
        r#"[tool.xpx]
select = ["python/source-derived-name"]
format = "json"

[tool.xpx.references]
name-paths = ["src"]
surname-directory = "papers"
title-acronym-paths = ["src/refs.py"]
surname-reference-paths = ["src/refs.py"]
allowed-names = ["distortion"]
"#,
    )
    .expect("write pyproject.toml");

    // Reference docstring lives in `src/refs.py` (a different file from the single checked target!).
    fs::write(
        tmp.join("src/refs.py"),
        r#""""Model notes.

References
----------
.. [1] Müller, A., & Lee, B. (2019). "MSTL: A Seasonal-Trend
   Decomposition Algorithm."
   Journal of Forecasting, 10(2), 1-20.
.. [2] Distortion, X. (2020). "Forecasting: Principles and Practice."
"""
"#,
    )
    .expect("write src/refs.py");

    // Target file `src/model.py` uses words derived from `papers/webel2025study` and `src/refs.py`.
    let target = tmp.join("src/model.py");
    fs::write(
        &target,
        r#"from typing import Literal

def webel_step(mstl_window: int, muller_alpha: float) -> Literal["webbing", "distortion"]:
    kim_ok = 1
    journal_ok = 2
    forecasting_ok = 3
    distortion_ok = 4
    return "distortion"
"#,
    )
    .expect("write src/model.py");

    // File outside `name-paths` should stay silent even when checked directly.
    let outside = tmp.join("other/scratch.py");
    fs::write(&outside, "def webel_step():\n    pass\n").expect("write outside");

    // Check ONLY the single file `src/model.py`: project-wide collection still discovers `webel`,
    // `mstl`, and `muller` from `papers/` and `src/refs.py`!
    let single = Command::new(bin)
        .args(["check"])
        .arg(&target)
        .output()
        .expect("run single-file check");
    assert_eq!(single.status.code(), Some(1));
    let items: serde_json::Value = serde_json::from_slice(&single.stdout).expect("valid json");
    let arr = items.as_array().expect("json array");
    assert_eq!(
        arr.len(),
        3,
        "expected webel_step, mstl_window, muller_alpha: {items}"
    );
    assert!(
        arr.iter()
            .all(|v| v["rule"] == "python/source-derived-name")
    );
    assert!(arr.iter().all(|v| v["line"] == 3));

    // Outside `name-paths` stays silent.
    let outside_out = Command::new(bin)
        .args(["check"])
        .arg(&outside)
        .output()
        .expect("run outside check");
    assert_eq!(outside_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&outside_out.stdout).trim(), "[]");

    // `--no-config` keeps `python/source-derived-name` silent.
    let no_cfg = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/source-derived-name",
            "--format",
            "json",
        ])
        .arg(&target)
        .output()
        .expect("run unconfigured check");
    assert_eq!(no_cfg.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&no_cfg.stdout).trim(), "[]");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_distinguishes_promoted_forecast_rules_from_deferred_typed_rules() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx_typed_select_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");
    let py_file = tmp.join("a.py");
    fs::write(&py_file, "x = 1\n").expect("write py");

    for selector in [
        "statsmodels/compare-f-test-robust-covariance",
        "compare-f-test-robust-covariance",
    ] {
        let out = Command::new(bin)
            .args(["check", "--no-config", "--select", selector])
            .arg(&py_file)
            .output()
            .expect("run xpx check");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for `--select {selector}`, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if cfg!(feature = "typed") {
            assert!(
                stderr.contains("queued for Phase 2"),
                "unexpected typed stderr for `{selector}`: {stderr}"
            );
        } else {
            assert!(
                stderr.contains(
                    "requires the typed build (build with --features typed; queued for Phase 2)"
                ),
                "unexpected pure stderr for `{selector}`: {stderr}"
            );
        }
    }

    for selector in [
        "statsforecast",
        "statsforecast/fitted-values-without-fitted",
        "mlforecast/intervals-without-calibration",
    ] {
        let out = Command::new(bin)
            .args([
                "check",
                "--no-config",
                "--type-check",
                "off",
                "--select",
                selector,
            ])
            .arg(&py_file)
            .output()
            .expect("check pure forecast selector");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{selector}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Default check still succeeds cleanly on pure code.
    let ok = Command::new(bin)
        .args(["check", "--no-config"])
        .arg(&py_file)
        .output()
        .expect("run default xpx check");
    assert_eq!(ok.status.code(), Some(0));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_rules_discovery_filters_determinism_and_single_rule_lookup() {
    let bin = env!("CARGO_BIN_EXE_xpx");

    // `xpx rules --format json` is deterministic (sorted by rule ID) and includes full metadata.
    let all_json_out = Command::new(bin)
        .args(["rules", "--format", "json"])
        .output()
        .expect("run xpx rules --format json");
    assert_eq!(all_json_out.status.code(), Some(0));
    let all_items: serde_json::Value =
        serde_json::from_slice(&all_json_out.stdout).expect("valid rules json");
    let arr = all_items.as_array().expect("rules json array");
    assert_ne!(arr.len(), 0);
    let ids: Vec<&str> = arr.iter().filter_map(|v| v["id"].as_str()).collect();
    assert_eq!(ids.len(), arr.len());
    assert!(
        ids.windows(2).all(|w| w[0] < w[1]),
        "rules JSON must be strictly sorted by rule ID"
    );
    let first = &arr[0];
    for key in [
        "id",
        "pack",
        "name",
        "severity",
        "fix_safety",
        "fixable",
        "tier",
        "requires_types",
        "summary",
    ] {
        assert!(first.get(key).is_some(), "missing key `{key}` in {first}");
    }

    // Filters: `--pack`, `--severity`, and `--fixable` compose cleanly.
    let filtered_out = Command::new(bin)
        .args([
            "rules",
            "--format",
            "json",
            "--pack",
            "arch",
            "--severity",
            "warning",
            "--fixable",
        ])
        .output()
        .expect("run filtered xpx rules");
    assert_eq!(filtered_out.status.code(), Some(0));
    let filtered: serde_json::Value =
        serde_json::from_slice(&filtered_out.stdout).expect("valid filtered json");
    let filtered_arr = filtered.as_array().expect("filtered array");
    assert_ne!(filtered_arr.len(), 0);
    for item in filtered_arr {
        assert_eq!(item["pack"], "arch");
        assert_eq!(item["severity"], "warning");
        assert_eq!(item["fixable"], true);
        assert_ne!(item["fix_safety"], "none");
        assert_eq!(item["requires_types"], false);
    }

    // Unknown `--pack` exits 2.
    let bad_pack = Command::new(bin)
        .args(["rules", "--pack", "no-such-pack"])
        .output()
        .expect("run unknown pack");
    assert_eq!(bad_pack.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_pack.stderr).contains("no-such-pack"));

    // `xpx rule <full-id>` renders structured text and JSON details.
    let rule_text = Command::new(bin)
        .args(["rule", "arch/reindex-is-default"])
        .output()
        .expect("run xpx rule text");
    assert_eq!(rule_text.status.code(), Some(0));
    let text = String::from_utf8_lossy(&rule_text.stdout);
    assert!(
        text.contains("id:             arch/reindex-is-default"),
        "{text}"
    );
    assert!(text.contains("pack:           arch"), "{text}");
    assert!(text.contains("severity:       warning"), "{text}");
    assert!(text.contains("fix-safety:     unsafe"), "{text}");
    assert!(text.contains("tier:           pure"), "{text}");
    assert!(text.contains("requires-types: false"), "{text}");

    let rule_json = Command::new(bin)
        .args(["rule", "arch/reindex-is-default", "--format", "json"])
        .output()
        .expect("run xpx rule json");
    assert_eq!(rule_json.status.code(), Some(0));
    let detail: serde_json::Value =
        serde_json::from_slice(&rule_json.stdout).expect("valid rule json");
    assert_eq!(detail["id"], "arch/reindex-is-default");
    assert_eq!(detail["pack"], "arch");
    assert_eq!(detail["name"], "reindex-is-default");
    assert_eq!(detail["severity"], "warning");
    assert_eq!(detail["fix_safety"], "unsafe");
    assert_eq!(detail["fixable"], true);
    assert_eq!(detail["tier"], "pure");
    assert_eq!(detail["requires_types"], false);

    // Meta-rules are also discoverable by full ID.
    let meta_json = Command::new(bin)
        .args(["rule", "xpx/unused-suppression", "--format", "json"])
        .output()
        .expect("run xpx rule meta");
    assert_eq!(meta_json.status.code(), Some(0));
    let meta: serde_json::Value =
        serde_json::from_slice(&meta_json.stdout).expect("valid meta json");
    assert_eq!(meta["pack"], "xpx");

    // Unknown rule ID and short-name-only lookups exit 2 with actionable error messages.
    let missing = Command::new(bin)
        .args(["rule", "does/not-exist"])
        .output()
        .expect("run unknown rule");
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("does/not-exist"));

    let short_name = Command::new(bin)
        .args(["rule", "reindex-is-default"])
        .output()
        .expect("run short rule name");
    assert_eq!(short_name.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&short_name.stderr).contains("arch/reindex-is-default"),
        "expected full-ID hint in stderr"
    );
}

#[test]
fn cli_check_statistics_ordering_empty_and_json_safety() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-stats-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let sample = tmp.join("sample.py");
    fs::write(
        &sample,
        "\
import typing as typing
from arch import arch_model
import pandas as pd

def run(y, df):
    a = df[\"a\"].apply(pd.Series)
    b = df[\"b\"].apply(pd.Series)
    c = arch_model(y).fit().forecast(horizon=3, reindex=False)
    return a, b, c
",
    )
    .expect("write sample.py");

    let selector = "python/import-alias,arch/reindex-is-default,pandas/apply-pd-series";

    // Text statistics sort by count descending (`pandas/apply-pd-series` = 2), then rule ID ascending.
    let text_out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            selector,
            "--statistics",
            "--format",
            "concise",
        ])
        .arg(&sample)
        .output()
        .expect("run text statistics");
    assert_eq!(text_out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&text_out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(
        lines[0].trim_start().starts_with("2  ") && lines[0].contains("pandas/apply-pd-series"),
        "{text}"
    );
    assert!(
        lines[1].trim_start().starts_with("1  ") && lines[1].contains("arch/reindex-is-default"),
        "{text}"
    );
    assert!(
        lines[2].trim_start().starts_with("1  ") && lines[2].contains("python/import-alias"),
        "{text}"
    );

    // JSON statistics keep stdout strictly valid JSON with zero stderr noise on normal runs.
    let json_out = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            selector,
            "--statistics",
            "--format",
            "json",
        ])
        .arg(&sample)
        .output()
        .expect("run json statistics");
    assert_eq!(json_out.status.code(), Some(1));
    assert!(
        json_out.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("valid stats json");
    let arr = parsed.as_array().expect("stats array");
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0]["rule"], "pandas/apply-pd-series");
    assert_eq!(arr[0]["count"], 2);
    assert_eq!(arr[0]["fixable"], 2);
    assert_eq!(arr[1]["rule"], "arch/reindex-is-default");
    assert_eq!(arr[1]["count"], 1);
    assert_eq!(arr[2]["rule"], "python/import-alias");
    assert_eq!(arr[2]["count"], 1);

    // Clean file emits empty JSON array `[]` and empty text stdout with exit 0.
    let clean = tmp.join("clean.py");
    fs::write(&clean, "x = 1\n").expect("write clean.py");
    let clean_json = Command::new(bin)
        .args(["check", "--no-config", "--statistics", "--format", "json"])
        .arg(&clean)
        .output()
        .expect("run clean json stats");
    assert_eq!(clean_json.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&clean_json.stdout).trim(), "[]");

    let clean_text = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--statistics",
            "--format",
            "concise",
        ])
        .arg(&clean)
        .output()
        .expect("run clean text stats");
    assert_eq!(clean_text.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&clean_text.stdout), "");

    // Missing path with `--statistics --format json` keeps stdout valid JSON `[]` and exits 2.
    let missing_json = Command::new(bin)
        .args(["check", "--no-config", "--statistics", "--format", "json"])
        .arg(tmp.join("missing.py"))
        .output()
        .expect("run missing json stats");
    assert_eq!(missing_json.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&missing_json.stdout).trim(), "[]");
    assert_ne!(String::from_utf8_lossy(&missing_json.stderr), "");

    // `--statistics --format github` is rejected with exit 2.
    let gh_stats = Command::new(bin)
        .args(["check", "--no-config", "--statistics", "--format", "github"])
        .arg(&clean)
        .output()
        .expect("run github stats");
    assert_eq!(gh_stats.status.code(), Some(2));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_github_format_escaping_multiline_unicode_and_severity_mapping() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-github-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let run_gh =
        |cwd: Option<&Path>, extra: &[&str], target: Option<&Path>| -> (Option<i32>, String) {
            let mut cmd = Command::new(bin);
            cmd.args(["check", "--no-config", "--format", "github"])
                .args(extra);
            if let Some(dir) = cwd {
                cmd.current_dir(dir);
            }
            if let Some(path) = target {
                cmd.arg(path);
            }
            let out = cmd.output().expect("run github format");
            assert_eq!(String::from_utf8_lossy(&out.stderr), "");
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        };

    // Filename with `,` and `%` verifies property escaping cross-platform.
    let target = tmp.join("mod,100%.py");
    fs::write(
        &target,
        "\
import typing as typing
import pymc as pm
from arch import arch_model

def run(y):
    label = \"café\"; _ = pm.Normal(\"x\", mu=0, sd=1)
    return arch_model(y).fit().forecast(
        horizon=3,
        reindex=False,
    )
",
    )
    .expect("write target");

    let (code, stdout) = run_gh(
        None,
        &[
            "--select",
            "python/import-alias,pymc/removed-sd-parameter,arch/reindex-is-default",
        ],
        Some(&target),
    );
    assert_eq!(code, Some(1));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");

    // Line 1: Info -> `::notice`, escaped filename in properties.
    assert!(lines[0].starts_with("::notice file="), "{}", lines[0]);
    assert!(lines[0].contains("mod%2C100%25.py"), "{}", lines[0]);
    assert!(
        lines[0].contains(",line=1,col=") && lines[0].contains(",endLine=1,endColumn="),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains(",title=xpx (python/import-alias)::"),
        "{}",
        lines[0]
    );

    // Line 6: Error -> `::error`, Unicode `café` before `sd=1` gives 1-based Unicode character columns (46..50).
    assert!(lines[1].starts_with("::error file="), "{}", lines[1]);
    assert!(
        lines[1].contains(
            ",line=6,col=46,endLine=6,endColumn=50,title=xpx (pymc/removed-sd-parameter)::"
        ),
        "{}",
        lines[1]
    );

    // Line 9: Warning -> `::warning`.
    assert!(lines[2].starts_with("::warning file="), "{}", lines[2]);
    assert!(
        lines[2].contains(",title=xpx (arch/reindex-is-default)::"),
        "{}",
        lines[2]
    );

    // Multi-line span omits `col`/`endColumn`; running from `tmp` with default `.` verifies
    // `file=` resolves to an absolute path (no `./` prefix) for GitHub Actions workspace matching.
    let multiline = tmp.join("multi.py");
    fs::write(
        &multiline,
        "import pandas as pd\ndef f(df):\n    return df[\"a\"].apply(\n        pd.Series\n    )\n",
    )
    .expect("write multi.py");
    let (ml_code, ml_stdout) = run_gh(Some(&tmp), &["--select", "pandas/apply-pd-series"], None);
    assert_eq!(ml_code, Some(1));
    let expected_ml_abs = std::path::absolute(&multiline).expect("abs multiline path");
    assert!(
        ml_stdout.starts_with(&format!(
            "::warning file={},line=3,endLine=5,title=xpx (pandas/apply-pd-series)::",
            expected_ml_abs.display()
        )),
        "{ml_stdout}"
    );
    assert!(
        !ml_stdout.contains("file=./")
            && !ml_stdout.contains(",col=")
            && !ml_stdout.contains(",endColumn="),
        "{ml_stdout}"
    );

    // Syntax error and IO error emit distinct `::error` annotations and keep stderr silent.
    let broken = tmp.join("broken.py");
    fs::write(&broken, "def broken(:\n    pass\n").expect("write broken.py");
    let (syn_code, syn_stdout) = run_gh(None, &[], Some(&broken));
    assert_eq!(syn_code, Some(1));
    assert!(
        syn_stdout.contains(",title=xpx (syntax-error)::"),
        "{syn_stdout}"
    );

    let (io_code, io_stdout) = run_gh(None, &[], Some(&tmp.join("missing.py")));
    assert_eq!(io_code, Some(2));
    assert!(io_stdout.contains(",title=xpx (io-error)::"), "{io_stdout}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_stdin_filename_applies_config_per_file_ignores_and_rejects_fix() {
    use std::io::Write as _;
    use std::process::Stdio;

    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-stdin-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).expect("create src");
    fs::create_dir_all(tmp.join("tests")).expect("create tests");

    fs::write(
        tmp.join("xpx.toml"),
        r#"
select = ["python/import-alias", "arch/reindex-is-default"]

[per-file-ignores]
"tests/**" = ["python/import-alias"]

[rules]
"arch/reindex-is-default" = "error"
"#,
    )
    .expect("write xpx.toml");

    let run_stdin = |args: &[&str], input: &[u8]| -> std::process::Output {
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
    };

    let sample = b"import typing as typing\nfrom arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n";
    let virtual_test = tmp.join("tests/virtual_only.py");
    let virtual_test_str = virtual_test.to_str().expect("utf8 path");

    // `-` + `--stdin-filename`: discovers `xpx.toml`, applies `per-file-ignores` + `[rules]` override,
    // reports the virtual path, and does not create any file on disk.
    let out = run_stdin(
        &[
            "check",
            "-",
            "--stdin-filename",
            virtual_test_str,
            "--format",
            "json",
        ],
        sample,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(!virtual_test.exists(), "stdin check must not write to disk");
    let items: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let arr = items.as_array().expect("json array");
    assert_eq!(
        arr.len(),
        1,
        "per-file-ignores should silence python/import-alias: {items}"
    );
    assert_eq!(arr[0]["rule"], "arch/reindex-is-default");
    assert_eq!(arr[0]["severity"], "error");
    assert_eq!(arr[0]["path"], virtual_test_str);

    // `--stdin-filename` without `-` also reads stdin and respects `--format github` + `--min-severity`.
    let virtual_src = tmp.join("src/virtual_app.py");
    let virtual_src_str = virtual_src.to_str().expect("utf8 path");
    let gh_out = run_stdin(
        &[
            "check",
            "--stdin-filename",
            virtual_src_str,
            "--format",
            "github",
            "--min-severity",
            "error",
        ],
        sample,
    );
    assert_eq!(gh_out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&gh_out.stderr), "");
    let gh_stdout = String::from_utf8_lossy(&gh_out.stdout);
    assert_eq!(gh_stdout.lines().count(), 1, "{gh_stdout}");
    assert!(gh_stdout.contains(virtual_src_str), "{gh_stdout}");
    assert!(
        gh_stdout.contains("title=xpx (arch/reindex-is-default)::"),
        "{gh_stdout}"
    );

    // Bare `-` without `--stdin-filename` reports path `-`.
    let bare_dash = run_stdin(
        &[
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "json",
            "-",
        ],
        b"import typing as typing\n",
    );
    assert_eq!(bare_dash.status.code(), Some(1));
    let bare_items: serde_json::Value =
        serde_json::from_slice(&bare_dash.stdout).expect("valid json");
    assert_eq!(bare_items[0]["path"], "-");

    // Invalid UTF-8 on stdin returns JSON `io-error` and exits 2.
    let bad_utf8 = run_stdin(
        &["check", "--no-config", "--format", "json", "-"],
        &[0xff, 0xfe, b'\n'],
    );
    assert_eq!(bad_utf8.status.code(), Some(2));
    let bad_items: serde_json::Value =
        serde_json::from_slice(&bad_utf8.stdout).expect("valid io-error json");
    assert_eq!(bad_items[0]["kind"], "io-error");

    // `.ipynb` virtual filenames (any case) are rejected with `io-error` and exit 2,
    // matching explicit disk notebook handling even when valid notebook JSON is piped.
    let nb_json = br#"{"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;
    for nb_name in ["demo.ipynb", "REPORT.IPYNB"] {
        let nb_out = run_stdin(
            &[
                "check",
                "--no-config",
                "--stdin-filename",
                nb_name,
                "--format",
                "json",
            ],
            nb_json,
        );
        assert_eq!(
            nb_out.status.code(),
            Some(2),
            "expected exit 2 for {nb_name}"
        );
        let nb_items: serde_json::Value =
            serde_json::from_slice(&nb_out.stdout).expect("valid ipynb io-error json");
        assert_eq!(nb_items[0]["kind"], "io-error");
        assert!(
            nb_items[0]["message"]
                .as_str()
                .is_some_and(|m| m.contains(".ipynb")),
            "{nb_items}"
        );
    }

    // `--fix` with `--stdin-filename` exits 2 before reading stdin (full combination matrix in unit tests).
    let fix_res = Command::new(bin)
        .args(["check", "--stdin-filename", virtual_src_str, "--fix"])
        .output()
        .expect("run stdin --fix");
    assert_eq!(fix_res.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&fix_res.stderr).contains("--fix"),
        "stderr: {}",
        String::from_utf8_lossy(&fix_res.stderr)
    );

    let _ = fs::remove_dir_all(&tmp);
}
