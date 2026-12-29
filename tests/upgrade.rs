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
    assert_eq!(pandas["unversioned_findings"], 1);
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
    assert!(text.contains("pandas=3.0\n  Findings without version metadata (1)\n  Will break / deprecated at target (1)"));
    assert!(text.contains("Newly redundant / cleanup opportunities (4)"));
    assert!(text.contains("Newly unlockable safe fixes (1)"));
    assert!(text.contains("analysis.py:7:"));
    assert!(text.contains("numpy.strings.slice on NumPy 2.3 or later"));
    assert!(text.contains("(safe fix requires numpy>=2.3)"));
    assert!(!text.contains("apply-pd-series"));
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
    let output = check(&["nested", "--target", "pandas=3.0.2"], "");
    assert!(String::from_utf8_lossy(&output.stdout).contains("(already applies)"));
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
    let args = ["-", "--target", "polars=1.0"];
    let result = report(&args, "");
    assert_eq!(result["targets"][0]["has_versioned_rules"], false);
    assert_eq!(result["targets"][0]["unversioned_findings"], 0);
    let output = check(&args, "");
    assert!(String::from_utf8_lossy(&output.stdout).contains("No version-bounded rules"));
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
fn modernization_warnings_are_cleanup() {
    let source = "import scipy as sp
import numpy as np
from skfolio.optimization import MeanRisk
np.log(np.linalg.det(a))
sp.spatial.cKDTree(x)
sp.sparse.csr_matrix(x)
sp.signal.sosfreqz(x)
sp.interpolate.Rbf(x,y)
np.log(sp.special.expit(x))
1 - sp.special.betainc(a, b, x)
sp.optimize.differential_evolution(f, bounds, seed=2)
MeanRisk(management_fees=0.1)
import pandas as pd
df.filter(items=['a', 'b'])
";
    let result = report(
        &[
            "-",
            "--target",
            "numpy=2.0",
            "--target",
            "scipy=1.18",
            "--target",
            "skfolio=1.14.4",
            "--target",
            "pandas=3.1",
        ],
        source,
    );
    let groups = &result["targets"];
    for group in groups.as_array().expect("targets") {
        assert_eq!(group["breaking"], json!([]));
    }
    assert_eq!(lines(&groups[0]["cleanup"]), [4]);
    assert_eq!(lines(&groups[1]["cleanup"]), [14]);
    assert_eq!(lines(&groups[2]["cleanup"]), [5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(lines(&groups[3]["cleanup"]), [12]);
}

const NUMPY_VARIANTS: &str = "import numpy as np
np.char.array(xs)
np.random.random_integers(10)
np.datetime64('2016-01-01T10:00+01:00')
np.array2string(a, style=str)
np.float_
np.dtype('a')
np.trapz(x)
np.in1d(x,y)
np.maximum(a,b,out)
np.typename(t)";

const PANDAS_VARIANTS: &str = "import pandas as pd
df['x'].str.replace(r'\\d+', '')
df['x'].sum(level='k')
pd.to_timedelta(x, unit='H')
df['x'][0] = 1
df.dtypes[0]
pd.Timestamp.utcnow()
df.groupby('k').apply(lambda g: g['k'].iloc[0])";

#[test]
fn release_specific_variants_start_at_their_own_boundaries() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "numpy=2.5",
            NUMPY_VARIANTS,
            &[
                "2.5", "1.11", "1.11", "1.14", "2.0", "2.0", "2.0", "2.0", "2.4", "2.5",
            ],
        ),
        (
            "pandas=3",
            PANDAS_VARIANTS,
            &["2.0", "1.3", "2.2", "2.2", "2.1", "3.0", "2.2"],
        ),
        (
            "scipy=1.18",
            "import scipy as sp
from scipy import odr
from scipy.spatial import tsearch, distance_matrix, minkowski_distance
from scipy.cluster.vq import py_vq
from scipy.interpolate import lagrange, pade, approximate_taylor_polynomial
from scipy.stats.stats import pearsonr
sp.signal.lombscargle(x, y, f, precenter=False)
sp.integrate.trapz(x)",
            &[
                "1.17", "1.18", "1.18", "1.18", "1.18", "1.18", "1.18", "1.18", "1.8", "1.17",
                "1.12",
            ],
        ),
        (
            "sklearn=1.8",
            "from sklearn.datasets import load_boston
from sklearn.externals import joblib
from sklearn.linear_model import Ridge, LogisticRegression
Ridge(normalize=True)
LogisticRegression(multi_class='ovr')
from sklearn.cluster import HDBSCAN
HDBSCAN()
from sklearn.metrics.cluster import entropy
from sklearn.compose import ColumnTransformer
ColumnTransformer([], force_int_remainder_cols=False)
from sklearn.tree import DecisionTreeRegressor
from sklearn.ensemble import GradientBoostingClassifier
DecisionTreeRegressor(max_features='auto')
GradientBoostingClassifier(max_features='auto')",
            &[
                "1.0", "0.23", "1.0", "1.5", "1.8", "1.8", "1.7", "1.1", "1.1",
            ],
        ),
        (
            "numpy=1.25",
            "import numpy as np
from numpy import typeDict, bool8, msort, product
np.typeDict
np.bool8
np.msort(x)
np.product(x)
values.tostring()
np.bincount(x, minlength=None)
np.fromstring(data, dtype=np.float64)
np.dtype('a')",
            &[
                "1.21", "1.24", "1.24", "1.25", "1.21", "1.24", "1.24", "1.25", "1.19", "1.19",
                "1.14",
            ],
        ),
        (
            "scipy=1.15",
            "import scipy as sp
from scipy import array
sp.pi
sp.sqrt(x)
from scipy.misc import derivative
sp.interpolate.interp2d(x,y,z)
sp.special.sph_harm(m,n,x,y)",
            &["1.12", "1.12", "1.12", "1.10", "1.10", "1.15"],
        ),
        (
            "dspy=3.5",
            "import dspy\ndspy.ReActV2('x -> y')\ndspy.TwoStepAdapter(foo)",
            &["3.5", "3.5"],
        ),
        (
            "optuna=3",
            "import optuna\ntrial.suggest_uniform('x', 0, 1)",
            &["3.0"],
        ),
    ];
    for &(target, source, expected) in cases {
        let result = report(&["-", "--target", target], source);
        assert_eq!(
            starts(&result["targets"][0]["breaking"]),
            expected,
            "{target}"
        );
    }
    for (target, expected) in [
        ("numpy=2.0", &[3, 4, 5, 6, 7, 8, 9][..]),
        ("numpy=2.4", &[3, 4, 5, 6, 7, 8, 9, 10][..]),
    ] {
        let old = report(&["-", "--target", target], NUMPY_VARIANTS);
        assert_eq!(lines(&old["targets"][0]["breaking"]), expected);
    }
    let old = report(&["-", "--target", "pandas=2.0"], PANDAS_VARIANTS);
    assert_eq!(lines(&old["targets"][0]["breaking"]), [2, 3]);
}

fn starts(bucket: &Value) -> Vec<&str> {
    bucket
        .as_array()
        .expect("breaking")
        .iter()
        .map(|d| d["since"].as_str().expect("since"))
        .collect()
}

#[test]
fn scipy_known_removals_and_unknown_dates_are_disjoint() {
    // Each release adds a contiguous group of lines. The final name is undated.
    let source = "import scipy as sp
sp.misc.comb(n, k)
from scipy.misc import comb
sp.comb(n,k)
from scipy.stats.stats import pearsonr
sp.linalg.pinv2(x)
sp.stats.binom_test(x)
sp.misc.derivative(f, x)
sp.derivative(f,x)
sp.signal.impulse2(system)
sp.linalg.tril(x)
sp.special.btdtr(x, y, z)
sp.special.btdtri(x, y, z)
sp.signal.cmplx_sort(x)
sp.stats.rvs_ratio_uniforms(f)
sp.integrate.romberg(f,a,b)
sp.linalg.kron(x,y)
sp.special.lpmn(m,n,x)
sp.linalg.slogdet(x)
";
    for (target, last) in [
        ("scipy=1.3", 4),
        ("scipy=1.8", 5),
        ("scipy=1.9", 6),
        ("scipy=1.10", 9),
        ("scipy=1.11", 11),
        ("scipy=1.12", 16),
        ("scipy=1.15", 18),
        ("scipy=1.18", 18),
    ] {
        let result = report(&["-", "--target", target], source);
        let group = &result["targets"][0];
        assert_eq!(
            lines(&group["breaking"]),
            (2..=last).collect::<Vec<_>>(),
            "{target}"
        );
        assert_eq!(group["unversioned_findings"], 1, "{target}");
    }
}

#[test]
fn deprecations_and_replacement_availability_have_independent_floors() {
    let numpy = "import numpy as np
np.AxisError
from numpy import AxisError
from numpy import ComplexWarning, array
np.in1d(x,y)
np.reshape(a, newshape=(3, 2))
np.quantile(a, q, interpolation='linear')
";
    for (target, expected) in [
        ("numpy=1.22", &[7][..]),
        ("numpy=1.25", &[7][..]),
        ("numpy=2.0", &[2, 3, 4, 5, 7][..]),
        ("numpy=2.1", &[2, 3, 4, 5, 6, 7][..]),
    ] {
        let result = report(&["-", "--target", target], numpy);
        assert_eq!(
            lines(&result["targets"][0]["breaking"]),
            expected,
            "{target}"
        );
    }
    let sklearn = "from sklearn.linear_model import LogisticRegression
LogisticRegression(penalty='none')
LogisticRegression(multi_class='ovr')
";
    let early = report(&["-", "--target", "sklearn=1.2"], sklearn);
    let group = &early["targets"][0];
    assert_eq!(lines(&group["breaking"]), [2]);
    assert_eq!(group["breaking"][0]["replacement_minimum"], "1.8");
    assert_eq!(group["unlocked_fixes"], json!([]));
    let late = report(&["-", "--target", "sklearn=1.8"], sklearn);
    assert_eq!(lines(&late["targets"][0]["breaking"]), [2, 3]);
    assert_eq!(lines(&late["targets"][0]["unlocked_fixes"]), [2]);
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
        assert_eq!(group["unversioned_findings"], 1);
        assert_eq!(lines(&group["breaking"]), [1]);
        assert_eq!(
            group["breaking"][0]["fix"]["edits"][0]["content"],
            "from scipy.stats import kendalltau_seasonal\nfrom scipy.stats.mstats import find_repeats"
        );
    }
}

#[test]
fn newly_safe_edits_do_not_repeat_active_finding_labels() {
    let output = check(
        &[
            "-",
            "--stdin-filename",
            "nested/module.py",
            "--target",
            "numpy=2.3",
        ],
        "import numpy as np\nnp.char.slice(x, 1, 2)\n",
    );
    let text = String::from_utf8(output.stdout).expect("terminal");
    let (active, fixes) = text
        .split_once("Newly unlockable safe fixes (1)")
        .expect("one unlock");
    assert!(active.contains("(already applies)"));
    assert!(fixes.contains("numpy/char-module"));
    assert!(!fixes.contains("(already applies)"));
    assert!(!fixes.contains("(safe fix requires"));
}

#[test]
fn numpy_names_and_modules_keep_unknown_dates_out_of_active_findings() {
    let source = "import numpy as np
np.histogram(a, normed=True)
np.asscalar(a)
np.rank(a)
np.alen(a)
from numpy import float, int
np.complex
np.loads(data)
np.MachAr
import numpy.dual
np.dual
np.os
np.fastCopyAndTranspose(a)
from numpy.testing import Tester, run_module_suite
np.testing.Tester
np.lib.math
import numpy.lib.math
np.ERR_UNKNOWN
np.Uint64
np.ERR_WARN
np.MAXDIMS
";
    let result = report(&["-", "--target", "numpy=2.0"], source);
    let group = &result["targets"][0];
    assert_eq!(group["unversioned_findings"], 2);
    assert_eq!(
        starts(&group["breaking"]),
        [
            "1.15", "1.16", "1.18", "1.19", "1.20", "1.20", "1.20", "1.22", "1.22", "1.23", "1.23",
            "1.24", "1.24", "1.25", "1.25", "1.25", "1.25", "1.25", "2.0", "2.0"
        ]
    );
}
