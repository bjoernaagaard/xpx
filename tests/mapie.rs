use std::path::Path;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn verify(rule: &str, source: &str, lines: &[usize]) -> String {
    let rules = RuleSet::from_selectors(&[format!("mapie/{rule}")], &[]).expect("MAPIE rule");
    let check = |src: &str| xpx::check_source(src, Path::new("example.py"), &rules);
    let result = check(source);
    assert!(result.syntax_error.is_none());
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        lines
    );
    let (fixed, _) = apply_fixes(source, &result.diagnostics, true);
    assert!(check(&fixed).syntax_error.is_none(), "{fixed}");
    fixed
}

#[test]
fn aci_requires_adaptation_on_the_same_model() {
    let fixed = verify(
        "aci-without-infinite-bounds",
        r#"from mapie.regression import TimeSeriesRegressor as Series
model = Series(method="aci")
model.predict(X_step, allow_infinite_bounds=False)
model.predict(X_step, **options)
model.adapt_conformal_inference(X_step, y_step)
other = Series(method="aci")
other.predict(X_step)
"#,
        &[3],
    );
    assert!(fixed.contains("model.predict(X_step, allow_infinite_bounds=True)"));
}
#[test]
fn confidence_levels_and_percentages() {
    let fixed = verify(
        "alpha-as-confidence-level",
        "from mapie.regression import SplitConformalRegressor as Split
from mapie.metrics.regression import regression_mwi_score
Split(model, confidence_level=alpha)
Split(model, confidence_level=[.05, 0.1])
regression_mwi_score(y, intervals, alpha)
Split(model, confidence_level=90)
Split(model, confidence_level=100)
with pytest.raises(ValueError):
    Split(model, confidence_level=95.0)
Split(model, confidence_level=[0.1, 0.9])
",
        &[3, 4, 5, 6, 7],
    );
    assert!(fixed.contains("confidence_level=[1 - .05, 1 - 0.1]"));
    assert!(fixed.contains("intervals, 1 - alpha)"));
    assert!(fixed.contains("confidence_level=0.90"));
    assert!(fixed.contains("confidence_level=alpha"));
}
#[test]
fn separate_training_and_calibration() {
    verify(
        "calibrate-on-training-rows",
        "import mapie
model.fit(X, y)
wrapped.conformalize(X, y)
X, y = held_out
wrapped.conformalize(X, y)
wrapped.conformalize(X_train_val, y)
wrapped.conformalize(X_training, y)
wrapped.conformalize(X_train[:10], y)
",
        &[3, 7],
    );
}
#[test]
fn only_score_seen_predictions() {
    verify(
        "coverage-on-seen-rows",
        "from mapie.metrics.regression import regression_coverage_score as score
cross.fit_conformalize(X, y)
_, intervals = cross.predict_interval(X)
score(y, intervals[:, :, 0])
X, y = held_out
score(y, cross.predict_interval(X)[1])
cross.conformalize(X, y)
score(y, cross.predict_interval(X)[1])
",
        &[3, 8],
    );
}
#[test]
fn deprecated_names_skip_expected_warnings() {
    let fixed = verify(
        "deprecated-in-mapie",
        "import mapie.risk_control as rc
from mapie.regression import JackknifeAfterBootstrapRegressor as Jack
risk = rc.BinaryClassificationRisk()
jack = Jack()
jack.predict(X, ensemble=True)
with pytest.warns(FutureWarning):
    jack.predict(X, ensemble=False)
other.predict(X, ensemble=False)
",
        &[3, 5],
    );
    assert!(fixed.contains("rc.BinaryRisk()"));
    assert!(fixed.contains("aggregate_point_predictions=True"));
}
#[test]
fn time_series_factory_preserves_the_model_origin() {
    verify(
        "deprecated-in-mapie",
        "from mapie.regression import TimeSeriesRegressor
def fitted(X, y):
    series = TimeSeriesRegressor(model)
    series.fit(X, y)
    return series
def step(X, y):
    series = fitted(X, y)
    series.update(X, y, gamma=0.1, optimize_beta=True)
",
        &[8, 8],
    );
}
#[test]
fn collapse_predictions_in_either_order() {
    let fixed = verify(
        "predict-and-predict-interval",
        "import mapie
y_pred = model.predict(X)
_, intervals = model.predict_interval(X)
_, labels = clf.predict_set(X)
pred = clf.predict(X)
clf.predict(Y)
",
        &[2, 5],
    );
    assert_eq!(
        fixed,
        "import mapie
y_pred, intervals = model.predict_interval(X)
pred, labels = clf.predict_set(X)
clf.predict(Y)
"
    );
}
#[test]
fn predict_function_uses_probabilities() {
    let fixed = verify(
        "predict-function-returns-labels",
        "from mapie.risk_control import BinaryClassificationController as Controller
Controller(model.predict, 'precision', target_level=0.8)
Controller(predict_function=model.predict_proba)
with pytest.raises(IndexError):
    Controller(model.predict)
def local(Controller):
    Controller(model.predict)
",
        &[2],
    );
    assert!(fixed.contains("Controller(model.predict_proba, 'precision', target_level=0.8)"));
}
#[test]
fn prefit_split_forms() {
    let fixed = verify(
        "prefit-estimator-not-fitted",
        "from mapie.regression import SplitConformalRegressor as Split
Split(model).fit(X, y)
Split(model, prefit=True).fit(X, y)
Split(NewEstimator()).fit(X, y)
Split(Wrapper(Model().fit(X, y)))
Split(model, **kwargs).fit(X, y)
Split(model, prefit=False).fit(X, y)
Split(model, # explain
).fit(X, y)
",
        &[2, 3, 4, 8],
    );
    assert_eq!(fixed.matches("prefit=False").count(), 2);
    assert!(fixed.contains("Split(model, prefit=False).fit(X, y)"));
}
#[test]
fn quantile_loss_uses_the_estimator_argument() {
    let fixed = verify(
        "quantile-estimator-loss",
        "from mapie.regression import ConformalizedQuantileRegressor as CQR
from sklearn.ensemble import GradientBoostingRegressor as Boost
from lightgbm import LGBMRegressor
CQR(Boost(random_state=0))
CQR(Boost(loss='squared_error'))
CQR(Boost('squared_error'))
CQR(LGBMRegressor())
CQR(Boost(**params))
CQR(Boost(loss=loss))
CQR(LGBMRegressor(objective='quantile'))
",
        &[4, 5, 6, 7],
    );
    assert_eq!(fixed.matches(r#"loss="quantile""#).count(), 2);
}
#[test]
fn batch_literal_confidence_loop() {
    let fixed = verify(
        "refit-per-confidence-level",
        "from mapie.regression import CrossConformalRegressor as Cross
intervals = {}
for level in (0.8, 0.9, 0.95):
    cross = Cross(model, confidence_level=level, cv=5, random_state=0)
    cross.fit_conformalize(X_train, y_train)
    intervals[level] = cross.predict_interval(X_test)[1][:, :, 0]
built = {v: Cross(model, confidence_level=v) for v in levels}
other = (Cross(model, confidence_level=q) for q in values)
",
        &[4, 7, 8],
    );
    assert!(fixed.contains("levels = [0.8, 0.9, 0.95]"));
    assert!(fixed.contains("confidence_level=levels"));
    assert!(fixed.contains("intervals[level] = y_pis[:, :, level_index]"));
}
#[test]
fn removed_imports_and_guards() {
    let fixed = verify(
        "removed-in-mapie",
        "import mapie.regression as reg
from mapie._typing import ArrayLike as Array
from mapie.metrics import hsic, regression_ssc
from mapie.metrics import hsic, top_label_ece
import mapie.estimator.estimator
reg.MapieRegressor()
if mapie_version < 1:
    reg.MapieRegressor()
try:
    from mapie.classification import MapieClassifier
except (AttributeError, ImportError):
    pass
from mapie.metrics import uncertainty, conditional
",
        &[2, 3, 4, 5, 6],
    );
    assert!(fixed.contains("from numpy.typing import ArrayLike as Array"));
    assert!(fixed.contains("from mapie.metrics.regression import hsic"));
}

#[test]
fn removed_argument_variants() {
    let fixed=verify("removed-in-mapie","from mapie.regression import SplitConformalRegressor as Split, TimeSeriesRegressor as Series
from mapie.metrics.regression import regression_mwi_score, regression_coverage_score
Split(model, alpha=compute())
Split(model, alpha=[0.1, 0.05])
regression_mwi_score(y, intervals, alpha=[0.1])
regression_coverage_score(y, low, high)
series = Series(model)
series.predict(X, alpha=alphas())
series.predict(X, alpha=cfg.level)
series.predict(X, alpha=[0.1, 0.2])
series.fit(X, y, sample_weight=w)
series.partial_fit(X, y)
wrapped.predict_set(X, alpha=0.1)
with pytest.raises(TypeError):
    wrapped.predict_set(X, alpha=0.1)
",&[3,4,5,6,8,9,10,11,12,13]);
    assert!(fixed.contains("alpha=compute()"));
    assert!(fixed.contains("alpha=[0.1]"));
    assert!(fixed.contains("confidence_level=[1 - 0.1, 1 - 0.05]"));
    assert!(fixed.contains("confidence_level=1 - cfg.level"));
    assert!(fixed.contains("series.update(X, y)"));
    assert!(fixed.contains(r#"fit_params={"sample_weight": w}"#));
    assert!(fixed.contains("wrapped.predict_set(X)"));
    assert!(!fixed.contains("np.column_stack"));
}

#[test]
fn removed_metric_stacking_and_keywords() {
    let fixed = verify(
        "removed-in-mapie",
        "import numpy as np
from mapie.metrics.regression import regression_mean_width_score, regression_coverage_score
from mapie.classification import SplitConformalClassifier
from mapie.regression import CrossConformalRegressor
regression_coverage_score(y, low, up)
regression_mean_width_score(low, up)
SplitConformalClassifier(model, method='top_k')
SplitConformalClassifier(model, method='aps', **options)
cross = CrossConformalRegressor(model)
cross.fit(X, y)
cross.fit_conformalize(X, y, sample_weight=w)
",
        &[5, 6, 7, 8, 10, 11],
    );
    assert!(fixed.contains("regression_coverage_score(y, np.column_stack([low, up]))[0]"));
    assert!(
        fixed.contains(
            "regression_mean_width_score(np.column_stack([low, up])[:, :, np.newaxis])[0]"
        )
    );
    assert!(fixed.contains("conformity_score='top_k'"));
    assert!(fixed.contains("cross.fit_conformalize(X, y)"));
}
#[test]
fn risk_method_and_ignored_bounds() {
    let fixed = verify(
        "risk-control-method",
        "from mapie.risk_control import SemanticSegmentationController as Control
Control(predict, risk='precision', method='crc')
Control(predict, method='ltt', confidence_level=.8)
Control(predict, method='crc', rcps_bound='hoeffding')
Control(predict, method='crc', confidence_level=None)
Control(predict, risk='precision', method='rcps')
Control(predict, method='rcps', **kwargs)
",
        &[2, 3, 4, 6, 6],
    );
    assert!(fixed.contains(r#"risk='precision', method="ltt", confidence_level=0.9"#));
    assert!(fixed.contains(r#"method="rcps", confidence_level=.8"#));
    assert!(!fixed.contains("rcps_bound"));
    assert!(fixed.contains("confidence_level=None"));
}
#[test]
fn time_series_split_binds_the_first_result() {
    let fixed = verify(
        "shuffled-time-series-split",
        "from sklearn.model_selection import train_test_split as split
from mapie.regression import TimeSeriesRegressor as Series
past, future = split(X, stratify=y)
Series().fit(past, y)
a, b = split(X)
Series().fit(a, y)
c, d = split(X)
Series().fit(d, c)
e, f = split(X)
e = other
Series().fit(e, y)
",
        &[3, 5],
    );
    assert!(fixed.contains("a, b = split(X, shuffle=False)"));
    assert!(fixed.contains("past, future = split(X, stratify=y)"));
}
#[test]
fn resampling_seeds_and_explicit_splitters() {
    let fixed = verify(
        "unseeded-resampling",
        "from mapie.regression import CrossConformalizedQuantileRegressor as Cross
from mapie.subsample import Subsample
from mapie.classification import SplitConformalClassifier
a = Cross(model, cv=10)
b = Cross(model, cv=-1)
c = Cross(model, cv=KFold(5))
d = Cross(model, **kwargs)
e = Subsample()
Subsample()
f = SplitConformalClassifier(model, conformity_score='raps')
",
        &[4, 8, 10],
    );
    assert_eq!(fixed.matches("random_state=0").count(), 3);
    verify(
        "unseeded-resampling",
        "import numpy as n
from mapie.subsample import Subsample
n.random.seed(42)
samples = Subsample()
",
        &[],
    );
}

#[test]
fn seed_exemption_is_file_wide_and_respects_imports() {
    verify(
        "unseeded-resampling",
        "from mapie.subsample import Subsample
def seed():
    import numpy as np
    np.random.seed(42)
samples = Subsample()
",
        &[],
    );
    let fixed = verify(
        "unseeded-resampling",
        "import mapie.regression as reg
from other import Subsample
from mapie.utils import train_conformalize_test_split as split
folds = reg.CrossConformalClassifier(model, cv=1)
quantiles = reg.CrossConformalizedQuantileRegressor(model, cv=5,)
parts = split(X, y, # keep this
    train_size=.5)
samples = Subsample()
",
        &[5, 6],
    );
    assert!(fixed.contains("cv=5, random_state=0)"));
    assert!(fixed.contains("# keep this"));
    assert!(fixed.contains("train_size=.5, random_state=0)"));
}

#[test]
fn audit4_mapie_b1_regressions() {
    // 1. Positional prefit withholds duplicate prefit=False fix.
    let pos_prefit = "from mapie.regression import SplitConformalRegressor
SplitConformalRegressor(model, 0.9, 'absolute', True).fit(X, y)
";
    assert_eq!(
        verify("prefit-estimator-not-fitted", pos_prefit, &[2]),
        pos_prefit
    );

    // 2. predict-and-predict-interval does not delete a binding read by the next line.
    let read_next = "import mapie
X = model.predict(X)
_, intervals = model.predict_interval(X)
";
    assert_eq!(
        verify("predict-and-predict-interval", read_next, &[2]),
        read_next
    );

    // 3. calibrate-on-training-rows works inside a function when module X, y are defined below.
    let below_vars = "from mapie.regression import SplitConformalRegressor
def eval_fn():
    model.fit(X, y)
    SplitConformalRegressor(model).conformalize(X, y)
X, y = load()
";
    verify("calibrate-on-training-rows", below_vars, &[4]);

    // 4. get_params() is not unwrapped as TimeSeriesRegressor.
    let get_params = "from mapie.regression import TimeSeriesRegressor
d = TimeSeriesRegressor(model).get_params()
d.update(gamma=0.1)
";
    verify("aci-without-infinite-bounds", get_params, &[]);

    // 5. from numpy.random import seed exempts unseeded-resampling even if np is shadowed locally.
    let from_seed = "from numpy.random import seed
from mapie.subsample import Subsample
seed(42)
def f(np):
    return Subsample()
";
    verify("unseeded-resampling", from_seed, &[]);
}
