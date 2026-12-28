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

    let nb_bytes = br#"{"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;
    let nb_lower = tmp.join("sample.ipynb");
    let nb_upper = tmp.join("REPORT.IPYNB");
    fs::write(&nb_lower, nb_bytes).expect("write lowercase ipynb");
    fs::write(&nb_upper, nb_bytes).expect("write uppercase ipynb");

    // Explicit `.ipynb` and `.IPYNB` exit 2 across pretty, concise, and JSON formats.
    for nb in [&nb_lower, &nb_upper] {
        for format in ["pretty", "concise", "json"] {
            let out = Command::new(bin)
                .args(["check", "--format", format])
                .arg(nb)
                .output()
                .expect("run xpx on ipynb");
            assert_eq!(
                out.status.code(),
                Some(2),
                "{} with --format {format} should exit 2",
                nb.display()
            );
            if format == "json" {
                let items: serde_json::Value =
                    serde_json::from_slice(&out.stdout).expect("valid json output");
                assert_eq!(items.as_array().map(Vec::len), Some(1));
                assert_eq!(items[0]["kind"], "io-error");
                assert!(
                    items[0]["message"]
                        .as_str()
                        .is_some_and(|m| m.contains(".ipynb"))
                );
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(stderr.contains(".ipynb"), "{stderr}");
            }
        }
    }

    // `--fix --unsafe-fixes` refuses the notebook without modifying its bytes.
    let fix_nb = Command::new(bin)
        .args(["check", "--fix", "--unsafe-fixes"])
        .arg(&nb_lower)
        .output()
        .expect("run xpx --fix on ipynb");
    assert_eq!(fix_nb.status.code(), Some(2));
    assert_eq!(
        fs::read(&nb_lower).expect("read notebook after --fix"),
        nb_bytes
    );

    // Mixed `sample.ipynb valid.py` still checks `valid.py` and exits 2.
    let valid_py = tmp.join("valid.py");
    fs::write(
        &valid_py,
        "from arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n",
    )
    .expect("write valid.py");
    let mixed = Command::new(bin)
        .args([
            "check",
            "--select",
            "arch/reindex-is-default",
            "--format",
            "json",
        ])
        .arg(&nb_lower)
        .arg(&valid_py)
        .output()
        .expect("run xpx mixed");
    assert_eq!(mixed.status.code(), Some(2));
    let mixed_items: serde_json::Value =
        serde_json::from_slice(&mixed.stdout).expect("valid mixed json");
    let mixed_arr = mixed_items.as_array().expect("json array");
    assert!(mixed_arr.iter().any(|item| item["kind"] == "io-error"));
    assert!(
        mixed_arr
            .iter()
            .any(|item| item["kind"] == "diagnostic" && item["rule"] == "arch/reindex-is-default")
    );

    // Directory traversal continues ignoring `.ipynb` files; clean directory exits 0.
    let clean_dir = tmp.join("dir_only");
    fs::create_dir_all(&clean_dir).expect("create clean_dir");
    fs::write(clean_dir.join("ignored.ipynb"), nb_bytes).expect("write dir ipynb");
    fs::write(clean_dir.join("clean.py"), "x = 1\n").expect("write clean.py");
    let dir_out = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&clean_dir)
        .output()
        .expect("run xpx on dir");
    assert_eq!(dir_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&dir_out.stdout).trim(), "[]");

    // Extensionless scripts and `.pyi` stubs passed explicitly are still checked.
    let script = tmp.join("myscript");
    let stub = tmp.join("types.pyi");
    fs::write(&script, "x = 1\n").expect("write script");
    fs::write(&stub, "x: int\n").expect("write stub");
    let explicit_ok = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&script)
        .arg(&stub)
        .output()
        .expect("run xpx on script and stub");
    assert_eq!(explicit_ok.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&explicit_ok.stdout).trim(), "[]");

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
