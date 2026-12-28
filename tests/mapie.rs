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
