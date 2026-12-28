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
