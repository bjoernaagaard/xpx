use std::fs;
use std::path::Path;
use std::process::Command;

use ruff_diagnostics::Applicability;
use xpx::config::Config;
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
fn pandas_lambda_in_assign_respects_receiver_proof_and_operator_floors() {
    let src = "\
import pandas as pd
df = pd.DataFrame({'a': [1, 2], 'b': [3, 4]})
df.assign(b=lambda d: d['a'] * 2)
df.assign(c=lambda d: -d['a'])
df.assign(d=lambda d: d['a'] ** 2)
df.assign(e=lambda d: k + d['a'])
df.assign(f=lambda d: d['a'] + k)
df.assign(g=lambda d: '%s' % d['a'])
df.assign(h=lambda d: d['a'].max() - d['a'])
df.assign(i=lambda d: 0.5 - d['a'].size)
df.assign(j=lambda d: (d['a'] @ d['b']) - d['a'])
df.assign(k=lambda d: d['a'].__class__.__name__)
df.assign(l=lambda d: d['a'].clip(**d['b']))
try:
    df.assign(m=lambda d: d['a'] + d['optional'])
except KeyError:
    pass
with suppress(KeyError):
    df.assign(n=lambda d: d['optional'])
pd.read_json('x.json', typ='series')[lambda d: d['a'] > 0]
unknown_frame.assign(o=lambda d: d['a'] * 2)
";
    let rule = "pandas/lambda-in-assign";

    // Table of (optional config, expected Safe indices among the 15 expressions above):
    // 0: `d['a'] * 2` (3.0), 1: `-d['a']` (3.0.1), 2: `d['a'] ** 2` (3.0.2);
    // 3..15 stay Unsafe (captured vars, `'%s' % ...`, scalar-left `Expression._with_op`
    // reductions and `@`, dunder attributes, `**` unpacking, `try`/`with` exception contexts,
    // `read_json(typ='series')`, and unverified receivers).
    for (spec, expected_safe) in [
        (None, &[][..]),
        (Some(">=3.0"), &[0][..]),
        (Some(">=3.0.1"), &[0, 1][..]),
        (Some(">=3.0.2"), &[0, 1, 2][..]),
    ] {
        let cfg = spec.map_or_else(Config::default, |s| {
            config_from_toml(&format!("[library-versions]\npandas = \"{s}\"\n"))
        });
        let got = fix_applicabilities(rule, src, &cfg);
        assert_eq!(got.len(), 15);
        let safe_indices: Vec<usize> = got
            .iter()
            .enumerate()
            .filter_map(|(i, a)| (*a == Applicability::Safe).then_some(i))
            .collect();
        assert_eq!(safe_indices, expected_safe, "spec={spec:?}");
    }
}

#[test]
fn numpy_rules_respect_per_variant_floors_and_safety_guards() {
    let char_src = "\
import numpy as np
a = np.char.upper(x)
b = np.char.slice(x, 1, 3)
c = np.char.equal(x, y)
d = np.char.multiply(x, 2)
e = np.char.partition(x, ',')
np.char.upper = spy
";
    assert_eq!(
        fix_applicabilities("numpy/char-module", char_src, &Config::default()),
        vec![Applicability::Unsafe; 6]
    );
    // NumPy 2.0 promotes `upper` (load only); `slice` needs 2.3; behavioral changes & store stay Unsafe.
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
            Applicability::Unsafe,
        ]
    );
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
            Applicability::Unsafe,
        ]
    );

    let removed_src = "\
import numpy as np
_ = np.quantile(a, 0.5, interpolation='linear')
_ = np.quantile(a, 0.5, interpolation=None)
_ = np.quantile(a, 0.5, None, None, False, 'linear', interpolation='lower')
_ = np.AxisError
_ = np.RankWarning
_ = np.trapz(y, x)
";
    assert_eq!(
        fix_applicabilities("numpy/removed-in-numpy-2", removed_src, &Config::default()),
        vec![Applicability::Unsafe; 6]
    );
    // 1.22 unlocks string-literal `interpolation=` without positional collision (not `None` or 6 pos args).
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
            Applicability::Unsafe,
        ]
    );
    // 1.25 unlocks `np.AxisError`; 2.0 unlocks `RankWarning` and `trapz`.
    assert_eq!(
        fix_applicabilities(
            "numpy/removed-in-numpy-2",
            removed_src,
            &config_from_toml("[library-versions]\nnumpy = \">=1.25\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    assert_eq!(
        fix_applicabilities(
            "numpy/removed-in-numpy-2",
            removed_src,
            &config_from_toml("[library-versions]\nnumpy = \">=2.0\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
        ]
    );
}

#[test]
fn scipy_rules_promote_at_1_15_while_keeping_zoom_unsafe() {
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
            &config_from_toml("[library-versions]\nscipy = \">=1.14\"\n")
        ),
        vec![Applicability::Unsafe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "scipy/default-that-warns",
            warn_src,
            &config_from_toml("[library-versions]\nscipy = \">=1.15\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
}

#[test]
fn pymc_distinguishes_since_6_0_from_6_4_and_convert_data_5_15_1() {
    let nuts_src = "\
import pymc as pm
with pm.Model():
    pm.sample(nuts_sampler_kwargs={'target_accept': 0.9})
    pm.sample(nuts_sampler_kwargs=None)
    pm.sample(nuts={'target_accept': 0.8}, nuts_sampler_kwargs={'max_treedepth': 12})
";
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-nuts-sampler-kwargs",
            nuts_src,
            &config_from_toml("[library-versions]\npymc = \">=6.0\"\n")
        ),
        vec![Applicability::Unsafe; 3]
    );
    // At 6.4+, dict literal promotes; `None` and duplicate `nuts=` stay Unsafe.
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-nuts-sampler-kwargs",
            nuts_src,
            &config_from_toml("[library-versions]\npymc = \">=6.4\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );

    let root_src = "\
import pymc as pm
_ = pm.floatX
_ = pm.convert_data
_ = pm.compute_log_prior
";
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-root-namespace",
            root_src,
            &config_from_toml("[library-versions]\npymc = \">=5.15.0\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-root-namespace",
            root_src,
            &config_from_toml("[library-versions]\npymc = \">=5.15.1\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );
    assert_eq!(
        fix_applicabilities(
            "pymc/deprecated-root-namespace",
            root_src,
            &config_from_toml("[library-versions]\npymc = \">=6.0\"\n")
        ),
        vec![Applicability::Safe; 3]
    );
}

#[test]
fn arch_rules_respect_4_12_5_0_6_2_and_non_version_guards() {
    let reindex_src = "\
from arch import arch_model
res = arch_model(y).fit()
res.forecast(horizon=3, reindex=False)
res.forecast(horizon=3, reindex=False, **opts)
";
    assert_eq!(
        fix_applicabilities(
            "arch/reindex-is-default",
            reindex_src,
            &config_from_toml("[library-versions]\narch = \">=6.1\"\n")
        ),
        vec![Applicability::Unsafe, Applicability::Unsafe]
    );
    assert_eq!(
        fix_applicabilities(
            "arch/reindex-is-default",
            reindex_src,
            &config_from_toml("[library-versions]\narch = \">=6.2\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );

    let removed_src = "\
from arch import arch_model
from arch.univariate import Normal
res = arch_model(y).fit()
res.hedgehog_plot(type='mean')
unknown_obj.hedgehog_plot(type='mean')
Normal(random_state=rs)
";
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
fn sklearn_rules_normalize_names_and_enforce_exact_floors_and_guards() {
    let removed_src = "\
from sklearn.linear_model import SGDClassifier, LogisticRegression, LassoCV
from sklearn.ensemble import AdaBoostClassifier, GradientBoostingClassifier
from sklearn.preprocessing import OneHotEncoder
SGDClassifier(loss='log')
GradientBoostingClassifier(loss='deviance')
AdaBoostClassifier(algorithm='SAMME')
OneHotEncoder(sparse=False)
LassoCV(n_alphas=50)
LogisticRegression(penalty='none')
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/removed-in-sklearn",
            removed_src,
            &Config::default()
        ),
        vec![Applicability::Unsafe; 6]
    );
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
            Applicability::Unsafe,
        ]
    );
    let cfg_1_7 = config_from_toml("[library-versions]\nsklearn = \">=1.7\"\n");
    assert_eq!(
        fix_applicabilities("sklearn/removed-in-sklearn", removed_src, &cfg_1_7),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );
    let cfg_1_8 = config_from_toml("[library-versions]\nscikit-learn = \">=1.8\"\n");
    assert_eq!(
        fix_applicabilities("sklearn/removed-in-sklearn", removed_src, &cfg_1_8),
        vec![Applicability::Safe; 6]
    );

    // `lasso_path` integer `alphas=` requires 1.9 (unlike `LassoCV` which gained it in 1.7);
    // `MDS()` default `init="random"` insertion stays Unsafe (changes default in 1.10).
    let dep_src = "\
from sklearn.linear_model import lasso_path
from sklearn.manifold import MDS
from sklearn.tree import DecisionTreeRegressor
lasso_path(X, y, n_alphas=50)
MDS(dissimilarity='precomputed', init='random')
MDS()
DecisionTreeRegressor(criterion='friedman_mse')
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-in-sklearn",
            dep_src,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.8\"\n")
        ),
        vec![
            Applicability::Unsafe,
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
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Safe,
        ]
    );
}

#[test]
fn sklearn_metric_api_rules_respect_floors_and_positional_guards() {
    // Metric API rules: `from_cv_results`, reordered effectful kwargs, and positional collisions
    // stay Unsafe.
    let rem_metric = "\
from sklearn.metrics import make_scorer, RocCurveDisplay
make_scorer(f, needs_proba=True)
RocCurveDisplay(fpr=a, tpr=b, estimator_name='m')
RocCurveDisplay.from_predictions(y, None, y_pred=p)
RocCurveDisplay.from_cv_results(cv_res, X, y, color='red')
RocCurveDisplay.from_estimator(est, X, y, color=get_color(), ax=get_ax())
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/removed-metric-api",
            rem_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.7\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );

    let dep_metric = "\
from sklearn.metrics import log_loss, PrecisionRecallDisplay
PrecisionRecallDisplay(precision=p, recall=r, estimator_name='m')
log_loss(y, y_pred=proba)
log_loss(y, None, y_pred=proba)
";
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-metric-api",
            dep_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.8\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Unsafe,
            Applicability::Unsafe,
        ]
    );
    assert_eq!(
        fix_applicabilities(
            "sklearn/deprecated-metric-api",
            dep_metric,
            &config_from_toml("[library-versions]\nscikit-learn = \">=1.9\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );
}

#[test]
fn category_encoders_linearmodels_and_mapie_respect_floors_and_guards() {
    let ce_src = "\
from category_encoders import OneHotEncoder, HashingEncoder
enc = OneHotEncoder()
enc.get_feature_names()
HashingEncoder(max_sample=100)
HashingEncoder(max_sample=next(it))
";
    assert_eq!(
        fix_applicabilities(
            "category_encoders/deprecated-in-category-encoders",
            ce_src,
            &config_from_toml("[library-versions]\ncategory_encoders = \">=2.6.4\"\n")
        ),
        vec![
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );

    // `linearmodels`: unused non-exported `ordering` import promotes at 5.0; `__all__` export,
    // submodule attribute read, conditional prior import, and `lsmr_options` never promote.
    let lm_src = "\
from linearmodels.__future__ import ordering
from linearmodels.iv.absorbing import AbsorbingLS
AbsorbingLS(y, x).fit(lsmr_options={'atol': 1e-6})
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_src,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    let lm_submod = "\
import linearmodels
import linearmodels.__future__.ordering
print(linearmodels.__future__.ordering)
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_submod,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    let lm_all = "\
from linearmodels.__future__ import ordering
__all__ = []
__all__.append('ordering')
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_all,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    let lm_rev = "\
import linearmodels.__future__.ordering
import linearmodels
print(linearmodels.__future__.ordering)
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_rev,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    let lm_cond = "\
if enabled:
    import linearmodels
import linearmodels.__future__.ordering
print(linearmodels.__version__)
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_cond,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![]
    );
    let lm_rebind = "\
from linearmodels.__future__ import ordering
if flag:
    ordering = 'custom'
print(ordering)
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_rebind,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
    let lm_class = "\
class Holder:
    from linearmodels.__future__ import ordering
print(Holder.ordering)
";
    assert_eq!(
        fix_applicabilities(
            "linearmodels/deprecated-in-linearmodels",
            lm_class,
            &config_from_toml("[library-versions]\nlinearmodels = \">=5.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );
}

#[test]
fn mapie_rules_respect_floors_and_guards() {
    // `mapie._typing` -> `numpy.typing` depends on `numpy` (1.20/1.21), NOT `mapie`.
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

    // `mapie/deprecated-in-mapie`: `BinaryClassificationRisk` (subclass of `BinaryRisk`) stays
    // Unsafe everywhere; proven `CrossConformalRegressor.predict(aggregate_predictions=)` promotes;
    // passing both `ensemble=` and `aggregate_predictions=` withholds fixes to avoid duplicate kwargs.
    let mapie_dep = "\
from mapie.risk_control import BinaryClassificationRisk as BCR
import mapie.risk_control as rc
rc.BinaryClassificationRisk()
isinstance(x, rc.BinaryClassificationRisk)
rc.BinaryClassificationRisk = Fake
from mapie.regression import CrossConformalRegressor, JackknifeAfterBootstrapRegressor
est = CrossConformalRegressor()
est.predict(X, aggregate_predictions='mean')
jab = JackknifeAfterBootstrapRegressor()
jab.predict(X, ensemble=True, aggregate_predictions=False)
unknown_m.predict(X, aggregate_predictions='mean')
";
    assert_eq!(
        fix_applicabilities(
            "mapie/deprecated-in-mapie",
            mapie_dep,
            &config_from_toml("[library-versions]\nmapie = \">=1.4.1\"\n")
        ),
        vec![
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Unsafe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );
}

#[test]
fn pymoo_and_sklego_respect_floors_and_guards() {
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
    // `pymoo/n-constr-keyword` stays Unsafe even at 0.6.0 (`Problem(n_constr=...)` populates
    // `self.data["n_constr"]` while `n_ieq_constr=` leaves `self.data` empty).
    let pymoo_constr = "\
from pymoo.core.problem import Problem
Problem(n_var=2, n_obj=1, n_constr=1)
";
    assert_eq!(
        fix_applicabilities(
            "pymoo/n-constr-keyword",
            pymoo_constr,
            &config_from_toml("[library-versions]\npymoo = \">=0.6.0\"\n")
        ),
        vec![Applicability::Unsafe]
    );

    // `sklego`: `as_frame=` at 0.5.1 (only without positional collision); proven `coefs_` vs unverified.
    let sklego_rem = "\
from sklego.datasets import load_penguins
load_penguins(give_pandas=True)
load_penguins(True, False, give_pandas=True)
";
    assert_eq!(
        fix_applicabilities(
            "sklego/removed-in-sklego",
            sklego_rem,
            &config_from_toml("[library-versions]\nsklego = \">=0.5.1\"\n")
        ),
        vec![Applicability::Safe, Applicability::Unsafe]
    );
    let sklego_dep = "\
import sklego.preprocessing as prep
import sklego.model_selection as ms
from sklego.model_selection import TimeGapSplit
from sklego.linear_model import DeadZoneRegressor
prep.PandasTypeSelector(include='number')
ms.KlusterFoldValidation()
TimeGapSplit(date_serie=s)
reg = DeadZoneRegressor().fit(X, y)
_ = reg.coefs_
_ = other_obj.coefs_
";
    assert_eq!(
        fix_applicabilities(
            "sklego/deprecated-in-sklego",
            sklego_dep,
            &config_from_toml("[library-versions]\nscikit-lego = \">=0.9.9\"\n")
        ),
        vec![
            Applicability::Unsafe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Safe,
            Applicability::Unsafe,
        ]
    );
}

const CLI_SAMPLE: &str = "\
import pandas as pd
import pymc as pm
from scipy import signal

df = pd.DataFrame({'a': [1, 2]})
out = df.assign(b=lambda d: d[\"a\"] * 2)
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

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_monorepo_project_boundaries_never_leak_parent_floors() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-lib-versions-mono-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    for dir in [
        "src",
        "pkgs/legacy",
        "pkgs/dynamic",
        "pkgs/poetry",
        "pkgs/buildsys",
        "pkgs/malformed",
        "pkgs/setuptools",
    ] {
        fs::create_dir_all(tmp.join(dir)).expect("create subpackage dir");
    }

    let sample = "import pandas as pd\ndf = pd.DataFrame({'a': [1]})\nout = df.assign(b=lambda d: d['a'] * 2)\n";
    fs::write(
        tmp.join("pyproject.toml"),
        "[project]\nname = \"root\"\ndependencies = [\"pandas>=3.0\"]\n",
    )
    .expect("write root pyproject");
    fs::write(
        tmp.join("pkgs/legacy/pyproject.toml"),
        "[project]\nname = \"legacy\"\ndependencies = [\"pandas>=1.5\"]\n",
    )
    .expect("write legacy pyproject");
    fs::write(
        tmp.join("pkgs/dynamic/pyproject.toml"),
        "[project]\nname = \"dynamic\"\ndynamic = [\"dependencies\"]\n",
    )
    .expect("write dynamic pyproject");
    fs::write(
        tmp.join("pkgs/poetry/pyproject.toml"),
        "[tool.poetry]\nname = \"poetry-pkg\"\n",
    )
    .expect("write poetry pyproject");
    fs::write(
        tmp.join("pkgs/buildsys/pyproject.toml"),
        "[build-system]\nrequires = [\"setuptools\"]\n",
    )
    .expect("write build-system pyproject");
    fs::write(
        tmp.join("pkgs/malformed/pyproject.toml"),
        "[project\nnot valid toml",
    )
    .expect("write malformed pyproject");
    fs::write(
        tmp.join("pkgs/setuptools/setup.cfg"),
        "[metadata]\nname = old-pkg\n",
    )
    .expect("write setup.cfg");

    let root_py = tmp.join("src/root_mod.py");
    let legacy_py = tmp.join("pkgs/legacy/old.py");
    let dynamic_py = tmp.join("pkgs/dynamic/dyn.py");
    let poetry_py = tmp.join("pkgs/poetry/poet.py");
    let buildsys_py = tmp.join("pkgs/buildsys/bs.py");
    let malformed_py = tmp.join("pkgs/malformed/bad.py");
    let setuptools_py = tmp.join("pkgs/setuptools/st.py");
    for f in [
        &root_py,
        &legacy_py,
        &dynamic_py,
        &poetry_py,
        &buildsys_py,
        &malformed_py,
        &setuptools_py,
    ] {
        fs::write(f, sample).expect("write python sample");
    }

    let out = Command::new(bin)
        .args(["check", "--fix", "--select", "pandas/lambda-in-assign"])
        .arg(&tmp)
        .output()
        .expect("run xpx across monorepo");
    assert_eq!(out.status.code(), Some(1));

    // Root file inherits root's `pandas>=3.0` and is safely rewritten.
    assert!(
        fs::read_to_string(&root_py)
            .expect("read root")
            .contains("pd.col('a') * 2")
    );
    // Every nested project boundary must NOT inherit root's `pandas>=3.0`.
    for (label, path) in [
        ("legacy", &legacy_py),
        ("dynamic", &dynamic_py),
        ("poetry", &poetry_py),
        ("buildsys", &buildsys_py),
        ("malformed", &malformed_py),
        ("setuptools", &setuptools_py),
    ] {
        assert_eq!(
            fs::read_to_string(path).expect("read subpackage"),
            sample,
            "{label} subpackage must not inherit parent pandas>=3.0 floor"
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_python_version_override_and_symlink_target_boundaries() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-lib-versions-py-sym-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("modern")).expect("create modern");
    fs::create_dir_all(tmp.join("legacy")).expect("create legacy");

    // 1. CLI `--python-version 3.11` overrides `[tool.xpx] python-version = "3.12"` so
    // `numpy>=2; python_version >= '3.12'` does NOT activate.
    fs::write(
        tmp.join("pyproject.toml"),
        r#"[project]
name = "py-override"
dependencies = [
    "numpy>=1.26",
    "numpy>=2 ; python_version >= '3.12'",
]

[tool.xpx]
python-version = "3.12"
"#,
    )
    .expect("write py-override pyproject");
    let py_target = tmp.join("example.py");
    let np_sample = "import numpy as np\nnp.trapz(y)\n";
    fs::write(&py_target, np_sample).expect("write example.py");

    let py311 = Command::new(bin)
        .args([
            "check",
            "--python-version",
            "3.11",
            "--fix",
            "--select",
            "numpy/removed-in-numpy-2",
        ])
        .arg(&py_target)
        .output()
        .expect("run xpx with --python-version 3.11");
    assert_eq!(py311.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&py_target).expect("read after py311"),
        np_sample,
        "--python-version 3.11 must prevent python_version >= 3.12 numpy>=2 floor from activating"
    );

    // 2. Explicit symlink inside `modern/` pointing to `legacy/model.py` resolves `legacy/`'s
    // `pandas>=1.5` boundary rather than `modern/`'s `pandas>=3.0`.
    #[cfg(unix)]
    {
        fs::write(
            tmp.join("modern/pyproject.toml"),
            "[project]\nname = \"modern\"\ndependencies = [\"pandas>=3.0\"]\n",
        )
        .expect("write modern pyproject");
        fs::write(
            tmp.join("legacy/pyproject.toml"),
            "[project]\nname = \"legacy\"\ndependencies = [\"pandas>=1.5\"]\n",
        )
        .expect("write legacy pyproject");
        let pd_sample = "import pandas as pd\ndf = pd.DataFrame({'a': [1]})\nout = df.assign(b=lambda d: d['a'] * 2)\n";
        let legacy_file = tmp.join("legacy/model.py");
        fs::write(&legacy_file, pd_sample).expect("write legacy model.py");
        let symlink_path = tmp.join("modern/linked.py");
        std::os::unix::fs::symlink("../legacy/model.py", &symlink_path).expect("create symlink");

        let sym_out = Command::new(bin)
            .args(["check", "--fix", "--select", "pandas/lambda-in-assign"])
            .arg(&symlink_path)
            .output()
            .expect("run xpx on symlink");
        assert_eq!(sym_out.status.code(), Some(1));
        assert_eq!(
            fs::read_to_string(&legacy_file).expect("read legacy target"),
            pd_sample,
            "symlink target in legacy package must not be rewritten using modern/ pandas>=3.0"
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}
