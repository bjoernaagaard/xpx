use std::io::Write as _;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn check(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xpx"))
        .current_dir("tests/fixtures/upgrade")
        .arg("check")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("launch xpx");
    if !stdin.is_empty() {
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(stdin.as_bytes())
            .expect("write fixture");
    }
    child.wait_with_output().expect("read check output")
}

fn report(args: &[&str], source: &str) -> Value {
    let mut options = vec!["--format", "json", "--exit-zero"];
    options.extend_from_slice(args);
    let output = check(&options, source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    serde_json::from_slice(&output.stdout).expect("valid JSON")
}

fn lines(bucket: &Value) -> Vec<u64> {
    bucket
        .as_array()
        .expect("array")
        .iter()
        .map(|d| d["line"].as_u64().expect("line"))
        .collect()
}

#[test]
fn pinned_upgrade_separates_active_advice_and_newly_safe_edits() {
    let args = [
        "analysis.py",
        "--target",
        "PANDAS=3.0",
        "--target",
        "numpy=2.0",
        "--target",
        "arch=6.2",
    ];
    let result = report(&args, "");
    assert_eq!(result["errors"], json!([]));
    let groups = result["targets"].as_array().expect("groups");
    assert_eq!(groups.len(), 3);
    let (arch, numpy, pandas) = (&groups[0], &groups[1], &groups[2]);
    assert_eq!(arch["library"], "arch");
    assert_eq!(arch["breaking"], json!([]));
    assert_eq!(lines(&arch["cleanup"]), [16, 17]);
    assert_eq!(lines(&arch["unlocked_fixes"]), [16]);
    assert_eq!(arch["cleanup"][1]["fix"]["applicability"], "unsafe");
    assert_eq!(numpy["library"], "numpy");
    assert_eq!(lines(&numpy["breaking"]), [12, 13]);
    assert_eq!(lines(&numpy["cleanup"]), [14]);
    assert_eq!(lines(&numpy["unlocked_fixes"]), [12]);
    assert_eq!(numpy["breaking"][1]["active_at_declared_floor"], false);
    assert_eq!(numpy["breaking"][1]["since"], "2.0");
    assert_eq!(numpy["breaking"][1]["replacement_minimum"], "1.25");
    assert_eq!(numpy["cleanup"][0]["replacement_minimum"], "2.3");
    assert_eq!(pandas["library"], "pandas");
    assert_eq!(pandas["has_versioned_rules"], true);
    let undated = &pandas["unversioned_findings"];
    assert_eq!(lines(undated), [11]);
    assert_eq!(undated[0]["rule"], "pandas/apply-pd-series");
    assert!(
        undated[0]["path"]
            .as_str()
            .expect("path")
            .ends_with("analysis.py")
    );
    assert_eq!(pandas["target_version"], "3.0");
    assert_eq!(lines(&pandas["breaking"]), [6]);
    assert_eq!(lines(&pandas["cleanup"]), [7, 8, 9, 10]);
    assert_eq!(lines(&pandas["unlocked_fixes"]), [7]);
    let fix = &pandas["unlocked_fixes"][0];
    assert_eq!(fix["rule"], "pandas/lambda-in-assign");
    assert_eq!(fix["active_at_declared_floor"], false);
    assert_eq!(fix["replacement_minimum"], "3.0");
    assert_eq!(fix["fix"]["applicability"], "safe");
    assert!(
        fix["fix"]["edits"][0]["content"]
            .as_str()
            .expect("text")
            .contains("pd.col")
    );
    let terminal = check(&args, "");
    assert_eq!(terminal.status.code(), Some(1));
    let text = String::from_utf8(terminal.stdout).expect("terminal");
    assert!(text.starts_with("arch=6.2\n  Will break / deprecated at target (0)"));
    assert!(text.contains("pandas=3.0\n  Will break / deprecated at target (1)"));
    assert!(text.contains("Newly redundant / cleanup opportunities (4)"));
    assert!(text.contains("Newly unlockable safe fixes (1)"));
    assert!(text.contains("analysis.py:7:"));
    assert!(text.contains("numpy.strings.slice on NumPy 2.3 or later"));
    assert!(text.contains("(safe fix requires numpy>=2.3)"));
    let (_, undated) = text
        .split_once("Findings without version metadata (1)")
        .expect("undated findings");
    assert!(undated.contains("analysis.py:11:"));
    assert!(undated.contains("[pandas/apply-pd-series]"));
}

#[test]
fn ordinary_output_retains_ungated_diagnostics_and_declared_fix_safety() {
    let plain = report(&["analysis.py"], "");
    let items = plain.as_array().expect("ordinary array");
    assert!(items.iter().any(|d| d["rule"] == "pandas/apply-pd-series"));
    let lambda = items.iter().find(|d| d["line"] == 7).expect("lambda");
    assert_eq!(lambda["fix"]["applicability"], "unsafe");
    assert!(lambda.get("since").is_none());
    let before = check(&["analysis.py", "--target", "pandas=3.0rc1"], "");
    assert!(before.status.success());
    assert!(!String::from_utf8_lossy(&before.stdout).contains("lambda-in-assign"));
}

#[test]
fn output_is_stable_across_argument_order_and_workers_and_respects_nested_floors() {
    let first = check(
        &[
            "analysis.py",
            "nested",
            "--target",
            "numpy=2",
            "--target",
            "pandas=3.0.2",
            "--format",
            "json",
            "-j",
            "1",
        ],
        "",
    );
    let second = check(
        &[
            "nested",
            "analysis.py",
            "--target",
            "pandas=3.0.2",
            "--target",
            "numpy=2",
            "--format",
            "json",
            "-j",
            "4",
        ],
        "",
    );
    assert_eq!(first.stdout, second.stdout);
    let result: Value = serde_json::from_slice(&first.stdout).expect("report");
    let pandas = &result["targets"][1];
    assert_eq!(lines(&pandas["cleanup"]), [7, 8, 9, 10, 3]);
    assert_eq!(lines(&pandas["unlocked_fixes"]), [7, 8, 9]);
    assert_eq!(pandas["cleanup"][4]["active_at_declared_floor"], true);
    let output = check(
        &[
            "-",
            "--stdin-filename",
            "nested/module.py",
            "--target",
            "numpy=2.4",
        ],
        "import numpy as np\nnp.in1d(x, y)\nnp.char.slice(x, 1, 2)\n",
    );
    let text = String::from_utf8(output.stdout).expect("terminal");
    let (active, fixes) = text
        .split_once("Newly unlockable safe fixes")
        .expect("fixes");
    assert!(
        active.lines().any(|line| line.contains("in1d")
            && line.ends_with("(already flagged at the declared minimum)"))
    );
    assert!(fixes.contains("numpy/char-module"));
    assert!(!fixes.contains("already flagged"));
}

#[test]
fn pymoo_changes_replacement_exactly_at_exclusive_upper_bounds() {
    let at =
        |target| report(&["intervals.py", "--target", target], "")["targets"][0]["breaking"].take();
    let old = at("pymoo=0.5");
    assert_eq!(lines(&old), [1]);
    assert_eq!(old[0]["until"], "0.6");
    assert_eq!(
        old[0]["fix"]["edits"][0]["content"],
        "pymoo.algorithms.soo.nonconvex.nelder_mead"
    );
    let mid = at("pymoo=0.6");
    assert_eq!(lines(&mid), [1, 2, 3]);
    assert_eq!(
        mid[0]["fix"]["edits"][0]["content"],
        "pymoo.algorithms.soo.nonconvex.nelder"
    );
    assert!(mid[0]["until"].is_null());
    assert_eq!(mid[1]["until"], "0.6.1.6");
    assert!(
        mid[1]["message"]
            .as_str()
            .expect("advice")
            .ends_with("from pymoo.core.problem.")
    );
    assert_eq!(mid[2]["fixable"], false);
    assert!(
        mid[2]["message"]
            .as_str()
            .expect("advice")
            .contains("requires pymoo 0.6.2")
    );
    let new = at("pymoo=0.6.1.6");
    assert_eq!(lines(&new), [1, 2, 3]);
    assert!(
        new[1]["message"]
            .as_str()
            .expect("advice")
            .ends_with("from pymoo.parallelization.")
    );
    assert_eq!(new[1]["since"], "0.6.1.6");
    assert!(new[1]["until"].is_null());
    assert_eq!(at("pymoo=0.6.2")[2]["fixable"], true);
}

#[test]
fn fixes_can_unlock_before_or_after_the_warning_and_in_a_different_package() {
    let source = "from scipy import io\nio.mmread('m.mtx')\nimport pymc as pm\npm.sample(nuts_sampler_kwargs={})\nfrom mapie._typing import NDArray\n";
    let args = [
        "-",
        "--no-config",
        "--target",
        "scipy=1.15",
        "--target",
        "pymc=6.0",
        "--target",
        "numpy=2.0",
    ];
    let result = report(&args, source);
    let groups = &result["targets"];
    assert_eq!(
        groups[0]["unlocked_fixes"][0]["rule"],
        "mapie/removed-in-mapie"
    );
    let mapie = &groups[0]["unlocked_fixes"][0];
    assert_eq!(mapie["replacement_package"], "numpy");
    assert_eq!(mapie["replacement_minimum"], "1.21");
    assert_eq!(groups[0]["breaking"], json!([]));
    assert_eq!(lines(&groups[1]["breaking"]), [4]);
    assert_eq!(groups[1]["breaking"][0]["replacement_minimum"], "6.4");
    assert_eq!(groups[1]["unlocked_fixes"], json!([]));
    assert_eq!(groups[2]["breaking"], json!([]));
    assert_eq!(lines(&groups[2]["unlocked_fixes"]), [2]);
    let later = report(
        &["-", "--target", "pymc=6.4", "--target", "scipy=1.18"],
        source,
    );
    assert_eq!(lines(&later["targets"][0]["unlocked_fixes"]), [4]);
    assert_eq!(lines(&later["targets"][1]["breaking"]), [2]);
}

#[test]
fn filters_and_syntax_errors_still_apply() {
    let result = report(
        &[
            "analysis.py",
            "--min-severity",
            "warning",
            "--target",
            "pandas=3.0",
        ],
        "",
    );
    assert_eq!(result["targets"][0]["cleanup"], json!([]));
    let ignored = check(
        &[
            "analysis.py",
            "--ignore",
            "pandas",
            "--target",
            "pandas=3.0",
        ],
        "",
    );
    assert!(ignored.status.success());
    let output = check(
        &["-", "--target", "pandas=3", "--format", "json"],
        "def bad(:",
    );
    assert_eq!(output.status.code(), Some(1));
    let invalid: Value = serde_json::from_slice(&output.stdout).expect("report");
    assert_eq!(invalid["errors"][0]["kind"], "syntax-error");
}

#[test]
fn rejects_bad_targets_and_conflicting_modes() {
    for invalid in [
        "pandas",
        "=3",
        "bad name=3",
        "pandsa=3.0",
        "python=3.13",
        "xpx=1",
        "optimize=1",
        "policy=1",
        "feature-engineering=1",
        "time-series=1",
        "pandas=",
        "pandas=invalid",
        "pandas==3",
        "pandas=>=3",
        "numpy=2.*",
    ] {
        let output = check(&["-", "--target", invalid], "");
        assert_eq!(output.status.code(), Some(2), "{invalid}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("--target"));
        if invalid == "python=3.13" {
            assert!(error.contains("--python-version"));
        }
    }
    for flags in [
        &["--target", "SCIKIT_learn=1.7"][..],
        &["--fix"],
        &["--diff"],
        &["--statistics"],
        &["--format", "github"],
        &["--format", "sarif"],
        &["--since", "HEAD"],
        &["--baseline", "unused.json"],
        &["--fail-on", "policy/internal"],
    ] {
        let mut args = vec!["analysis.py", "--target", "sklearn=1.6"];
        args.extend_from_slice(flags);
        let output = check(&args, "");
        assert_eq!(output.status.code(), Some(2), "{flags:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--target"));
    }
}

#[test]
fn notebook_does_not_unlock_an_import_edit_in_another_cell() {
    let code = |source: &str| {
        json!({
            "cell_type": "code", "execution_count": 1, "metadata": {}, "outputs": [], "source": source
        })
    };
    let notebook = json!({
        "nbformat": 4, "nbformat_minor": 5, "metadata": {},
        "cells": [
            code("from pandas import DataFrame\ndf = DataFrame()"),
            code("df.assign(b=lambda d: d[\"a\"] * 2)")
        ],
    });
    let result = report(
        &[
            "-",
            "--stdin-filename",
            "demo.ipynb",
            "--target",
            "pandas=3",
        ],
        &notebook.to_string(),
    );
    let pandas = &result["targets"][0];
    assert_eq!(pandas["cleanup"][0]["cell"], 2);
    assert_eq!(pandas["cleanup"][0]["fixable"], false);
    assert_eq!(pandas["unlocked_fixes"], json!([]));
}

#[test]
fn configured_severity_controls_filters_and_exit_but_not_impact() {
    let source = "import numpy as np\nnp.float_\nimport pandas as pd\ndf = pd.DataFrame()\ndf.assign(b=lambda d: d['a'] * 2)\n";
    let args = [
        "-",
        "--config",
        "overrides/xpx.toml",
        "--target",
        "numpy=2",
        "--target",
        "pandas=3",
    ];
    let result = report(&args, source);
    let groups = &result["targets"];
    assert_eq!(groups[0]["breaking"][0]["severity"], "hint");
    assert_eq!(groups[0]["cleanup"], json!([]));
    assert_eq!(groups[1]["cleanup"][0]["severity"], "error");
    assert_eq!(groups[1]["breaking"], json!([]));
    let mut filtered = args.to_vec();
    filtered.extend(["--min-severity", "error"]);
    let result = report(&filtered, source);
    assert_eq!(result["targets"][0]["breaking"], json!([]));
    assert_eq!(lines(&result["targets"][1]["cleanup"]), [5]);
    assert_eq!(check(&filtered, source).status.code(), Some(1));
}

#[test]
fn known_pack_without_coverage_is_distinct_from_a_clean_report() {
    let args = ["-", "--target", "shap=1.0"];
    let result = report(&args, "");
    assert_eq!(result["targets"][0]["has_versioned_rules"], false);
    assert_eq!(result["targets"][0]["unversioned_findings"], json!([]));
    let output = check(&args, "");
    assert!(String::from_utf8_lossy(&output.stdout).contains("No version-bounded rules"));
}

#[cfg(feature = "typed")]
#[test]
fn polars_target_reports_only_active_migrations_and_preserves_intrinsic_safety() {
    let source = "import polars as pl\npl.Categorical(ordering='lexical')\npl.Categorical(ordering='physical')\npl.Series(['1']) + 2\n";
    let result = report(&["-", "--target", "polars=2.0"], source);
    let polars = &result["targets"][0];
    assert_eq!(polars["has_versioned_rules"], true);
    assert_eq!(lines(&polars["breaking"]), [2, 3]);
    assert_eq!(lines(&polars["unlocked_fixes"]), [2]);
    assert_eq!(polars["breaking"][1]["fix"]["applicability"], "unsafe");
}

#[test]
fn mixed_import_only_rewrites_names_active_at_target() {
    let source = "from pymoo.util.misc import euclidean_distance, calc_perpendicular_distance\n";
    let early = report(&["-", "--target", "pymoo=0.5"], source);
    let breaking = &early["targets"][0]["breaking"];
    assert_eq!(lines(breaking), [1]);
    assert_eq!(
        breaking[0]["fix"]["edits"][0]["content"],
        "from pymoo.indicators.distance_indicator import euclidean_distance\nfrom pymoo.util.misc import calc_perpendicular_distance"
    );
    let late = report(&["-", "--target", "pymoo=0.6.1.6"], source);
    assert_eq!(lines(&late["targets"][0]["breaking"]), [1, 1]);
}

#[test]
fn quoted_rewrites_respect_python_f_string_syntax() {
    let source = r#"from sklearn.metrics import make_scorer, roc_auc_score, RocCurveDisplay
from sklearn.tree import DecisionTreeRegressor
f"{make_scorer(roc_auc_score, needs_proba=True)}"
f"{DecisionTreeRegressor(criterion='mse')}"
f"{DecisionTreeRegressor(criterion='friedman_mse')}"
f"{RocCurveDisplay.from_predictions(y, score, color='red')}"
make_scorer(roc_auc_score, needs_proba=True)
"#;
    let at = |python| {
        report(
            &["-", "--python-version", python, "--target", "sklearn=1.9"],
            source,
        )["targets"][0]
            .take()
    };
    let old = at("3.10");
    assert_eq!(lines(&old["breaking"]), [3, 4, 5, 6, 7]);
    assert_eq!(lines(&old["unlocked_fixes"]), [7]);
    assert_eq!(lines(&at("3.12")["unlocked_fixes"]), [3, 4, 5, 6, 7]);
}

#[test]
fn removed_keywords_affect_exit_status_from_deprecation_onward() {
    let source = "import scipy as sp
sp.sparse.linalg.cg(A, b, tol=1e-5)
sp.optimize.fmin_l_bfgs_b(f, x, iprint=1)
";
    let args = ["-", "--target", "scipy=1.18", "--format", "json"];
    let result = check(&args, source);
    assert_eq!(result.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&result.stdout).expect("report");
    let breaking = &json["targets"][0]["breaking"];
    assert_eq!(lines(breaking), [2, 3]);
    // The fixture declares SciPy 1.14. Only tol was deprecated by then.
    assert_eq!(breaking[0]["active_at_declared_floor"], true);
    assert_eq!(breaking[1]["active_at_declared_floor"], false);
}

#[test]
fn equivalent_spellings_agree_before_removal() {
    let source = "import numpy as np
import numpy.oldnumeric
np.oldnumeric
np.numarray
import scipy as sp
from scipy import array, pi
sp.sqrt(x)
sp.pi
from scipy.signal import hann
sp.signal.gaussian(10, 2)
from scipy.misc import central_diff_weights
sp.misc.central_diff_weights(3)
";
    let result = report(
        &["-", "--target", "scipy=1.10", "--target", "numpy=1.9"],
        source,
    );
    let groups = &result["targets"];
    assert_eq!(lines(&groups[0]["breaking"]), [2, 3, 4]);
    // Constants like pi had no deprecation wrapper; don't move them with array.
    assert_eq!(lines(&groups[1]["breaking"]), [6, 7, 9, 10, 11, 12]);
    assert_eq!(
        groups[1]["breaking"][0]["fix"]["edits"][0]["content"],
        "from scipy import pi\nfrom numpy import array"
    );
}

#[test]
fn intrinsic_errors_win_over_rule_level_cleanup_tags() {
    let source = "from pymoo.indicators.hv import HV
HV()
HV(ref_point=F.max(axis=0))
from sklearn.metrics import make_scorer, roc_auc_score
make_scorer(roc_auc_score, greater_is_better=True)
";
    let result = report(
        &["-", "--target", "pymoo=0.6", "--target", "sklearn=1.4"],
        source,
    );
    let groups = &result["targets"];
    assert_eq!(lines(&groups[0]["breaking"]), [2]);
    assert_eq!(lines(&groups[0]["cleanup"]), [3]);
    assert_eq!(lines(&groups[1]["breaking"]), [5]);
    assert_eq!(groups[1]["cleanup"], json!([]));
}

#[test]
fn unlock_only_edits_do_not_count_as_active_issues() {
    let source = "import numpy as np
np.AxisError
from mapie._typing import NDArray
";
    let args = ["-", "--no-config", "--target", "numpy=1.25"];
    let result = check(&args, source);
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("Newly unlockable safe fixes (2)"));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "Checked 1 Python files.\n"
    );
    let mut json_args = args.to_vec();
    json_args.extend(["--format", "json"]);
    let output = check(&json_args, source);
    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).expect("report");
    assert_eq!(lines(&json["targets"][0]["unlocked_fixes"]), [2, 3]);
    let mixed = check(&args, &format!("{source}np.float\n"));
    assert_eq!(mixed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&mixed.stderr).contains("found 1 issue(s)"));
}

#[test]
fn unversioned_scipy_names_do_not_take_or_expand_shared_edits() {
    for names in [
        "kendalltau_seasonal, find_repeats",
        "find_repeats, kendalltau_seasonal",
    ] {
        let source = format!("from scipy.stats import {names}\n");
        let result = report(&["-", "--target", "scipy=1.18"], &source);
        let group = &result["targets"][0];
        assert_eq!(lines(&group["unversioned_findings"]), [1]);
        assert_eq!(lines(&group["breaking"]), [1]);
        assert_eq!(
            group["breaking"][0]["fix"]["edits"][0]["content"],
            "from scipy.stats import kendalltau_seasonal\nfrom scipy.stats.mstats import find_repeats"
        );
    }
}
