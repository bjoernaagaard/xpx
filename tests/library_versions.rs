use std::fs;
use std::path::Path;
use std::process::Command;

use ruff_diagnostics::Applicability;
use xpx::config::Config;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn rule_set(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid rule selector")
}

fn config_from_toml(toml: &str) -> Config {
    Config::parse_xpx_toml(toml, Path::new("/proj"), None).expect("valid xpx.toml")
}

fn config_from_pyproject(toml: &str) -> Config {
    Config::parse_pyproject_toml(toml, Path::new("/proj"), None)
        .expect("valid pyproject.toml")
        .expect("has [tool.xpx]")
}

fn fix_applicabilities(rule: &str, source: &str, config: &Config) -> Vec<Applicability> {
    let result =
        xpx::check_source_with_config(source, Path::new("sample.py"), &rule_set(rule), config);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result
        .diagnostics
        .iter()
        .filter_map(|d| d.fix.as_ref().map(ruff_diagnostics::Fix::applicability))
        .collect()
}

#[test]
fn pandas_lambda_in_assign_promotes_only_at_pandas_3_0() {
    let src = "import pandas as pd\ndf = df.assign(b=lambda d: d[\"a\"] * 2)\n";
    let rule = "pandas/lambda-in-assign";

    assert_eq!(
        fix_applicabilities(rule, src, &Config::default()),
        vec![Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            rule,
            src,
            &config_from_toml("[library-versions]\npandas = \">=2.2, <3.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            rule,
            src,
            &config_from_toml("[library-versions]\npandas = \">=3.0\"\n")
        ),
        vec![Applicability::Safe]
    );
}

#[test]
fn numpy_rules_respect_per_variant_floors_and_behavioral_guards() {
    let char_src = "\
import numpy as np
a = np.char.upper(x)
b = np.char.slice(x, 1, 3)
c = np.char.equal(x, y)
d = np.char.multiply(x, 2)
e = np.char.partition(x, ',')
";
    // Unconfigured: all 5 unsafe.
    assert_eq!(
        fix_applicabilities("numpy/char-module", char_src, &Config::default()),
        vec![Applicability::Unsafe; 5]
    );
    // NumPy 2.0: `upper` promotes; `slice` requires 2.3; `equal`/`multiply`/`partition` stay Unsafe.
    assert_eq!(
        fix_applicabilities(
            "numpy/char-module",
            char_src,
            &config_from_toml("[library-versions]\nnumpy = \">=2.0\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    // NumPy 2.3: `upper` and `slice` promote; behavioral-change functions still stay Unsafe.
    assert_eq!(
        fix_applicabilities(
            "numpy/char-module",
            char_src,
            &config_from_toml("[library-versions]\nnumpy = \">=2.3\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );

    let removed_src = "\
import numpy as np
_ = np.quantile(a, 0.5, interpolation='linear')
_ = np.quantile(a, 0.5, interpolation='linear', **kw)
_ = np.AxisError
_ = np.RankWarning
_ = np.trapz(y, x)
";
    assert_eq!(
        fix_applicabilities("numpy/removed-in-numpy-2", removed_src, &Config::default()),
        vec![Applicability::Unsafe; 5]
    );
    // 1.22 unlocks `interpolation=` -> `method=` (only without `**kw`).
    assert_eq!(
        fix_applicabilities(
            "numpy/removed-in-numpy-2",
            removed_src,
            &config_from_toml("[library-versions]\nnumpy = \"1.22\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    // 1.25 unlocks `np.AxisError` -> `np.exceptions.AxisError`, NOT `RankWarning` or `trapz` (2.0).
    assert_eq!(
        fix_applicabilities(
            "numpy/removed-in-numpy-2",
            removed_src,
            &config_from_toml("[library-versions]\nnumpy = \">=1.25\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    // 2.0 unlocks `RankWarning` and `trapz` too; `**kw` still stays Unsafe.
    assert_eq!(
        fix_applicabilities(
            "numpy/removed-in-numpy-2",
            removed_src,
            &config_from_toml("[library-versions]\nnumpy = \">=2.0\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
        ]
    );
}

#[test]
fn scipy_rules_promote_at_1_15_and_1_18_while_keeping_zoom_unsafe() {
    let signal_src = "from scipy import signal\nsignal.sosfreqz(sos)\n";
    assert_eq!(
        fix_applicabilities(
            "scipy/legacy-signal",
            signal_src,
            &config_from_toml("[library-versions]\nscipy = \">=1.14\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "scipy/legacy-signal",
            signal_src,
            &config_from_toml("[library-versions]\nscipy = \">=1.15\"\n")
        ),
        vec![Applicability::Safe]
    );

    let warn_src = "\
from scipy import io, ndimage
io.mmread('matrix.mtx')
ndimage.zoom(arr, 2.0, grid_mode=True)
";
    assert_eq!(
        fix_applicabilities(
            "scipy/default-that-warns",
            warn_src,
            &config_from_toml("[library-versions]\nscipy = \">=1.17\"\n")
        ),
        vec![Applicability::Unsafe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "scipy/default-that-warns",
            warn_src,
            &config_from_toml("[library-versions]\nscipy = \">=1.18\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
}

#[test]
fn pymc_distinguishes_rule_since_6_0_from_replacement_floor_6_4() {
    let nuts_src = "\
import pymc as pm
with pm.Model():
    pm.sample(nuts_sampler_kwargs={'target_accept': 0.9})
    pm.sample(nuts={'target_accept': 0.8}, nuts_sampler_kwargs={'max_treedepth': 12})
";
    // PyMC 6.0 matches rule `since: "6.0"`, but `nuts=` for external samplers requires 6.4+.
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-nuts-sampler-kwargs",
            nuts_src,
            &config_from_toml("[library-versions]\npymc = \">=6.0\"\n")
        ),
        vec![Applicability::Unsafe, Applicability::Unsafe]
    );
    // PyMC 6.4 promotes the rename, while duplicate `nuts=`+`nuts_sampler_kwargs=` stays Unsafe.
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-nuts-sampler-kwargs",
            nuts_src,
            &config_from_toml("[library-versions]\npymc = \">=6.4\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );

    let root_src = "\
import pymc as pm
_ = pm.floatX
_ = pm.compute_log_prior
";
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-root-namespace",
            root_src,
            &config_from_toml("[library-versions]\npymc = \">=5.0\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-root-namespace",
            root_src,
            &config_from_toml("[library-versions]\npymc = \">=6.0\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );
}

#[test]
fn arch_rules_respect_4_12_5_0_6_2_and_receiver_proof() {
    let reindex_src = "\
from arch import arch_model
arch_model(y).fit().forecast(horizon=3, reindex=False)
";
    assert_eq!(
        fix_applicabilities(
            "arch/reindex-is-default",
            reindex_src,
            &config_from_toml("[library-versions]\narch = \">=6.1\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "arch/reindex-is-default",
            reindex_src,
            &config_from_toml("[library-versions]\narch = \">=6.2\"\n")
        ),
        vec![Applicability::Safe]
    );

    let removed_src = "\
from arch import arch_model
from arch.univariate import Normal
res = arch_model(y).fit()
res.hedgehog_plot(type='mean')
unknown_obj.hedgehog_plot(type='mean')
Normal(random_state=rs)
";
    // 4.12 unlocks proven `res.hedgehog_plot`, keeps unverified receiver and `Normal` (5.0) Unsafe.
    assert_eq!(
        fix_applicabilities(
            "arch/removed-in-arch",
            removed_src,
            &config_from_toml("[library-versions]\narch = \">=4.12\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    // 5.0 also unlocks `Normal(random_state=...)`; unverified receiver still stays Unsafe.
    assert_eq!(
        fix_applicabilities(
            "arch/removed-in-arch",
            removed_src,
            &config_from_toml("[library-versions]\narch = \">=5.0\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Safe,
        ]
    );
}

#[test]
fn sklearn_rules_normalize_names_and_gate_pr14_and_versioned_variants() {
    let removed_src = "\
from sklearn.linear_model import SGDClassifier, LogisticRegression
from sklearn.ensemble import AdaBoostClassifier, GradientBoostingClassifier
from sklearn.preprocessing import OneHotEncoder
SGDClassifier(loss='log')
GradientBoostingClassifier(loss='deviance')
AdaBoostClassifier(algorithm='SAMME')
OneHotEncoder(sparse=False)
LogisticRegression(penalty='none')
";
    // Unconfigured: all 5 version-gated edits (including PR #14 log_loss & SAMME) stay Unsafe.
    assert_eq!(
        fix_applicabilities(
            "sklearn/removed-in-sklearn",
            removed_src,
            &Config::default()
        ),
        vec![Applicability::Unsafe; 5]
    );
    // `scikit_learn>=1.1` (PEP 503 normalized) unlocks both `log_loss` edits only.
    let pyproj_1_1 =
        config_from_pyproject("[project]\ndependencies = [\"scikit_learn>=1.1\"]\n[tool.xpx]\n");
    assert_eq!(
        fix_applicabilities("sklearn/removed-in-sklearn", removed_src, &pyproj_1_1),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    // `sklearn = ">=1.6"` (import-root alias) unlocks `AdaBoostClassifier(algorithm='SAMME')` and `OneHotEncoder(sparse=)`.
    let cfg_1_6 = config_from_toml("[library-versions]\nsklearn = \">=1.6\"\n");
    assert_eq!(
        fix_applicabilities("sklearn/removed-in-sklearn", removed_src, &cfg_1_6),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );
    // `scikit-learn = ">=1.8"` unlocks `C=np.inf` too.
    let cfg_1_8 = config_from_toml("[library-versions]\nscikit-learn = \">=1.8\"\n");
    assert_eq!(
        fix_applicabilities("sklearn/removed-in-sklearn", removed_src, &cfg_1_8),
        vec![Applicability::Safe; 5]
    );

    // `lasso_path` integer `alphas=` came in 1.7 (distinct from deprecation `since: 1.9`).
    let dep_src = "\
from sklearn.linear_model import lasso_path
from sklearn.manifold import MDS
from sklearn.tree import DecisionTreeRegressor
lasso_path(X, y, n_alphas=50)
MDS(dissimilarity='precomputed', init='random')
DecisionTreeRegressor(criterion='friedman_mse')
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-in-sklearn",
            dep_src,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.7\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-in-sklearn",
            dep_src,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.9\"\n")
        ),
        vec![Applicability::Safe; 3]
    );

    // Metric API rules: 1.4 (`response_method`), 1.7 (`RocCurveDisplay`), 1.8 (`PrecisionRecallDisplay`), 1.9 (`y_proba`).
    let rem_metric = "\
from sklearn.metrics import make_scorer, RocCurveDisplay
make_scorer(f, needs_proba=True)
RocCurveDisplay(fpr=a, tpr=b, estimator_name='m')
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/removed-metric-api",
            rem_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.4\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "sklearn/removed-metric-api",
            rem_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.7\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );

    let dep_metric = "\
from sklearn.metrics import log_loss, PrecisionRecallDisplay
PrecisionRecallDisplay(precision=p, recall=r, estimator_name='m')
log_loss(y, y_pred=proba)
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-metric-api",
            dep_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.8\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-metric-api",
            dep_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.9\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );
}

#[test]
fn category_encoders_linearmodels_and_mapie_respect_declared_floors() {
    // category_encoders: 2.6 (`get_feature_names_out`) vs 2.6.4 (`max_sample=`).
    let ce_src = "\
from category_encoders import OneHotEncoder, HashingEncoder
enc = OneHotEncoder()
enc.get_feature_names()
HashingEncoder(max_sample=100)
";
    assert_eq!(
        fix_applicabilities(
            "category_encoders/deprecated-in-category-encoders",
            ce_src,
            &config_from_toml("[library-versions]\ncategory_encoders = \">=2.6\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "category_encoders/deprecated-in-category-encoders",
            ce_src,
            &config_from_toml("[library-versions]\ncategory-encoders = \">=2.6.4\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );

    // linearmodels: 4.18 (`absorb_options=`) vs 5.0 (`ordering` import).
    let lm_src = "\
from linearmodels.__future__ import ordering
from linearmodels.iv.absorbing import AbsorbingLS
AbsorbingLS(y, x).fit(lsmr_options={'atol': 1e-6})
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_src,
            &config_from_toml("[library-versions]\nlinearmodels = \">=4.18\"\n")
        ),
        vec![Applicability::Unsafe, Applicability::Safe]
    );
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_src,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );

    // mapie: `mapie._typing` -> `numpy.typing` depends on `numpy` (1.20/1.21), NOT `mapie`!
    let mapie_typing = "from mapie._typing import ArrayLike, NDArray\n";
    assert_eq!(
        fix_applicabilities(
            "mapie/removed-in-mapie",
            mapie_typing,
            &config_from_toml("[library-versions]\nmapie = \">=1.5\"\nnumpy = \">=1.20\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "mapie/removed-in-mapie",
            mapie_typing,
            &config_from_toml("[library-versions]\nnumpy = \">=1.21\"\n")
        ),
        vec![Applicability::Safe]
    );

    // mapie/deprecated-in-mapie: 1.4 (`BinaryRisk`) vs 1.4.1 (`aggregate_point_predictions`).
    let mapie_dep = "\
from mapie.risk_control import BinaryClassificationRisk
m.predict(X, aggregate_predictions='mean')
";
    assert_eq!(
        fix_applicabilities(
            "mapie/deprecated-in-mapie",
            mapie_dep,
            &config_from_toml("[library-versions]\nmapie = \">=1.4\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "mapie/deprecated-in-mapie",
            mapie_dep,
            &config_from_toml("[library-versions]\nmapie = \">=1.4.1\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );
}

#[test]
fn pymoo_and_sklego_respect_declared_floors() {
    // pymoo: 0.6.0 (`n_ieq_constr`, `FEAS`) vs 0.6.1.6 (`pymoo.parallelization`).
    let pymoo_dep = "\
from pymoo.core.problem import StarmapParallelization
from pymoo.optimize import minimize
res = minimize(problem, algo)
res.pop.get('feasible')
";
    assert_eq!(
        fix_applicabilities(
            "pymoo/deprecated-in-pymoo",
            pymoo_dep,
            &config_from_toml("[library-versions]\npymoo = \">=0.6.0\"\n")
        ),
        vec![Applicability::Unsafe, Applicability::Safe]
    );
    assert_eq!(
        fix_applicabilities(
            "pymoo/deprecated-in-pymoo",
            pymoo_dep,
            &config_from_toml("[library-versions]\npymoo = \">=0.6.1.6\"\n")
        ),
        vec![Applicability::Safe, Applicability::Safe]
    );
    let pymoo_constr =
        "from pymoo.core.problem import Problem\nProblem(n_var=2, n_obj=1, n_constr=1)\n";
    assert_eq!(
        fix_applicabilities(
            "pymoo/n-constr-keyword",
            pymoo_constr,
            &config_from_toml("[library-versions]\npymoo = \">=0.6.0\"\n")
        ),
        vec![Applicability::Safe]
    );

    // sklego: `give_pandas=` -> `as_frame=` requires 0.5.1 (distinct from removal `since: 0.6.6`).
    let sklego_rem = "from sklego.datasets import load_penguins\nload_penguins(give_pandas=True)\n";
    assert_eq!(
        fix_applicabilities(
            "sklego/removed-in-sklego",
            sklego_rem,
            &config_from_toml("[library-versions]\nsklearn = \">=1.8\"\nsklego = \">=0.5.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "sklego/removed-in-sklego",
            sklego_rem,
            &config_from_toml("[library-versions]\nsklego = \">=0.5.1\"\n")
        ),
        vec![Applicability::Safe]
    );
    let sklego_dep =
        "from sklego.model_selection import TimeGapSplit\nTimeGapSplit(date_serie=s)\n";
    assert_eq!(
        fix_applicabilities(
            "sklego/deprecated-in-sklego",
            sklego_dep,
            &config_from_toml("[library-versions]\nscikit-lego = \">=0.9.9\"\n")
        ),
        vec![Applicability::Safe]
    );
}

const CLI_SAMPLE: &str = "\
import pandas as pd
import pymc as pm
from scipy import signal

df = df.assign(b=lambda d: d[\"a\"] * 2)
signal.sosfreqz(sos)
with pm.Model():
    pm.sample(nuts_sampler_kwargs={'target_accept': 0.9})
";

const CLI_SELECT: &str =
    "pandas/lambda-in-assign,scipy/legacy-signal,pymc/deprecated-nuts-sampler-kwargs";

#[test]
fn cli_pyproject_dependencies_and_lockfile_ignorance() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-lib-versions-dep-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    // 1. Lockfile-only (`uv.lock`) + unpinned `pyproject.toml` MUST keep version-gated fixes Unsafe.
    fs::write(
        tmp.join("pyproject.toml"),
        "[project]\nname = \"demo\"\ndependencies = [\"pandas\"]\n",
    )
    .expect("write unpinned pyproject");
    fs::write(
        tmp.join("uv.lock"),
        "[[package]]\nname = \"pandas\"\nversion = \"3.0.1\"\n",
    )
    .expect("write uv.lock");
    let target = tmp.join("analysis.py");
    fs::write(&target, CLI_SAMPLE).expect("write analysis.py");

    let locked_only = Command::new(bin)
        .args(["check", "--fix", "--select", CLI_SELECT])
        .arg(&target)
        .output()
        .expect("run xpx with uv.lock only");
    assert_eq!(locked_only.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&target).expect("read target"),
        CLI_SAMPLE,
        "uv.lock must never promote unpinned dependencies to Safe"
    );

    // 2. Pure PEP 621 `pyproject.toml` (no `[tool.xpx]`) with declared floors + marker-gated dep.
    fs::write(
        tmp.join("pyproject.toml"),
        r#"[project]
name = "demo"
dependencies = [
    "pandas>=3.0",
    "scipy>=1.15 ; sys_platform == 'linux'",
    "pymc>=6.0",
]
"#,
    )
    .expect("write pep621 pyproject");

    let pep621_fix = Command::new(bin)
        .args(["check", "--fix", "--select", CLI_SELECT])
        .arg(&target)
        .output()
        .expect("run xpx with pep621 pyproject");
    assert_eq!(pep621_fix.status.code(), Some(1));
    let after_pep621 = fs::read_to_string(&target).expect("read after pep621");
    assert!(
        after_pep621.contains("pd.col(\"a\") * 2"),
        "pandas>=3.0 should safely fix lambda-in-assign:\n{after_pep621}"
    );
    assert!(
        after_pep621.contains("signal.sosfreqz(sos)"),
        "platform-marker-gated scipy>=1.15 must stay Unsafe:\n{after_pep621}"
    );
    assert!(
        after_pep621.contains("nuts_sampler_kwargs="),
        "pymc>=6.0 must stay Unsafe (replacement requires 6.4+):\n{after_pep621}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_library_versions_overrides_no_config_and_validation() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-lib-versions-ovr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let target = tmp.join("analysis.py");
    fs::write(&target, CLI_SAMPLE).expect("write analysis.py");
    fs::write(
        tmp.join("pyproject.toml"),
        "[project]\nname = \"demo\"\ndependencies = [\"pandas>=3.0\"]\n",
    )
    .expect("write pyproject");
    fs::write(
        tmp.join("xpx.toml"),
        "[library-versions]\npandas = \"<3.0\"\npymc = \"6.4\"\nscipy = \">=1.15\"\n",
    )
    .expect("write xpx.toml");

    // `xpx.toml` `[library-versions]` overrides sibling `pyproject.toml` floors.
    let override_fix = Command::new(bin)
        .args(["check", "--fix", "--select", CLI_SELECT])
        .arg(&target)
        .output()
        .expect("run xpx with xpx.toml overrides");
    assert_eq!(override_fix.status.code(), Some(1));
    let after_override = fs::read_to_string(&target).expect("read after override");
    assert!(
        after_override.contains("lambda d: d[\"a\"] * 2"),
        "xpx.toml `pandas = <3.0` override must suppress pyproject pandas>=3.0:\n{after_override}"
    );
    assert!(
        after_override.contains("signal.freqz_sos(sos)"),
        "xpx.toml `scipy = >=1.15` should safely fix sosfreqz:\n{after_override}"
    );
    assert!(
        after_override.contains("pm.sample(nuts={'target_accept': 0.9})"),
        "xpx.toml `pymc = 6.4` should safely fix nuts_sampler_kwargs:\n{after_override}"
    );

    // `--no-config` ignores both `xpx.toml` and `pyproject.toml`, keeping all fixes Unsafe.
    fs::write(&target, CLI_SAMPLE).expect("reset target");
    let no_cfg = Command::new(bin)
        .args(["check", "--no-config", "--fix", "--select", CLI_SELECT])
        .arg(&target)
        .output()
        .expect("run xpx --no-config");
    assert_eq!(no_cfg.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&target).expect("read after --no-config"),
        CLI_SAMPLE
    );

    // Invalid `[library-versions]` specifier exits with code 2.
    fs::write(
        tmp.join("xpx.toml"),
        "[library-versions]\npandas = \"not-a-valid-spec\"\n",
    )
    .expect("write invalid xpx.toml");
    let bad_spec = Command::new(bin)
        .args(["check"])
        .arg(&target)
        .output()
        .expect("run xpx with invalid library-versions");
    assert_eq!(bad_spec.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_spec.stderr).contains("library-versions"));

    // Confirm safe-only apply_fixes helper works end-to-end when promoted.
    let cfg = config_from_toml("[library-versions]\npandas = \">=3.0\"\n");
    let res = xpx::check_source_with_config(
        "import pandas as pd\ndf = df.assign(b=lambda d: d['a'] + 1)\n",
        Path::new("a.py"),
        &rule_set("pandas/lambda-in-assign"),
        &cfg,
    );
    let (fixed, applied) = apply_fixes(
        "import pandas as pd\ndf = df.assign(b=lambda d: d['a'] + 1)\n",
        &res.diagnostics,
        false,
    );
    assert_eq!(applied, 1);
    assert!(fixed.contains("pd.col('a') + 1"));

    let _ = fs::remove_dir_all(&tmp);
}
