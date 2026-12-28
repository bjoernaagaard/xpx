use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("feature_engine/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("pipeline.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn arbitrary_outlier_capper_empty_checks_positional_and_keyword_dicts() {
    let source = r#"from feature_engine.outliers import ArbitraryOutlierCapper

a = ArbitraryOutlierCapper()
b = ArbitraryOutlierCapper(max_capping_dict=None, min_capping_dict={})
c = ArbitraryOutlierCapper(None, {})
d = ArbitraryOutlierCapper(missing_values="ignore")
ok1 = ArbitraryOutlierCapper(max_capping_dict={"age": 100})
ok2 = ArbitraryOutlierCapper(None, {"age": 0})
ok3 = ArbitraryOutlierCapper({"age": 100})
ok4 = ArbitraryOutlierCapper(max_capping_dict=bounds)
ok5 = ArbitraryOutlierCapper(**kwargs)
ok6 = ArbitraryOutlierCapper(*args)
"#;
    let diags = check("arbitrary-outlier-capper-empty", source);
    assert_eq!(diags.len(), 4);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}

#[test]
fn decision_tree_encoder_unseen_no_fill_handles_missing_and_none() {
    let source = r#"from feature_engine.encoding import DecisionTreeEncoder

a = DecisionTreeEncoder(unseen="encode")
b = DecisionTreeEncoder(unseen="encode", fill_value=None)
ok1 = DecisionTreeEncoder(unseen="encode", fill_value=0.0)
ok2 = DecisionTreeEncoder(unseen="ignore")
ok3 = DecisionTreeEncoder(unseen="encode", **kwargs)
"#;
    let diags = check("decision-tree-encoder-unseen-no-fill", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"a = DecisionTreeEncoder(unseen="encode", fill_value=0)"#));
    assert!(fixed.contains(r#"b = DecisionTreeEncoder(unseen="encode", fill_value=0)"#));
    assert!(check("decision-tree-encoder-unseen-no-fill", &fixed).is_empty());
}

#[test]
fn forecasting_nonpositive_periods_covers_scalar_fixable_and_unfixable_lists() {
    let source = r#"from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures

a = LagFeatures(variables=["sales"], periods=0)
b = WindowFeatures(variables=["sales"], window=7, periods=-1)
c = LagFeatures(variables=["sales"], periods=[0, 1, 7])
d = LagFeatures(variables=["sales"], periods=[-2, +3, 0x0, 7])
e = LagFeatures(variables=["sales"], periods=[0, -1])
f = LagFeatures(variables=["sales"], periods=[0, *extra])
g = WindowFeatures(variables=["sales"], window=7, periods=[0, 1])
h = LagFeatures(
    variables=["sales"],
    periods=[
        0,  # drop
        7,
    ],
)
ok1 = LagFeatures(variables=["sales"], periods=[1, 7])
ok2 = WindowFeatures(variables=["sales"], window=7, periods=-offset)
"#;
    let diags = check("forecasting-nonpositive-periods", source);
    assert_eq!(diags.len(), 8);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_some());
    assert!(diags[2].fix.is_some());
    assert!(diags[3].fix.is_some());
    assert!(diags[4].fix.is_none());
    assert!(diags[5].fix.is_none());
    assert!(diags[6].fix.is_none());
    assert!(diags[7].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains(r#"a = LagFeatures(variables=["sales"], periods=1)"#));
    assert!(fixed.contains(r#"b = WindowFeatures(variables=["sales"], window=7, periods=1)"#));
    assert!(fixed.contains(r#"c = LagFeatures(variables=["sales"], periods=[1, 7])"#));
    assert!(fixed.contains(r#"d = LagFeatures(variables=["sales"], periods=[+3, 7])"#));
}

#[test]
fn quantiles_capping_invalid_fold_checks_bounds_and_rewrites_to_auto() {
    let source = r#"from feature_engine.outliers import OutlierTrimmer, Winsorizer

a = Winsorizer(capping_method="quantiles", fold=1.5)
b = OutlierTrimmer(capping_method="quantiles", fold=0.25)
c = Winsorizer(capping_method="quantiles", fold=0.0)
d = Winsorizer(capping_method="quantiles", fold=1)
e = OutlierTrimmer(capping_method="quantiles", fold=-0.05)
ok1 = Winsorizer(capping_method="quantiles", fold=0.05)
ok2 = Winsorizer(capping_method="quantiles", fold=0.20)
ok3 = Winsorizer(capping_method="quantiles", fold="auto")
ok4 = Winsorizer(capping_method="iqr", fold=1.5)
"#;
    let diags = check("quantiles-capping-invalid-fold", source);
    assert_eq!(diags.len(), 5);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 5);
    assert!(fixed.contains(r#"a = Winsorizer(capping_method="quantiles", fold="auto")"#));
    assert!(fixed.contains(r#"e = OutlierTrimmer(capping_method="quantiles", fold="auto")"#));
    assert!(check("quantiles-capping-invalid-fold", &fixed).is_empty());
}

#[test]
fn smart_corr_missing_values_raise_handles_default_and_explicit_method() {
    let source = r#"from feature_engine.selection import SmartCorrelatedSelection

a = SmartCorrelatedSelection(missing_values="raise")
b = SmartCorrelatedSelection(selection_method="missing_values", missing_values="raise")
ok1 = SmartCorrelatedSelection(selection_method="variance", missing_values="raise")
ok2 = SmartCorrelatedSelection(missing_values="ignore")
ok3 = SmartCorrelatedSelection(missing_values="raise", **kwargs)
ok4 = SmartCorrelatedSelection(selection_method=method, missing_values="raise")
"#;
    let diags = check("smart-corr-missing-values-raise", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"a = SmartCorrelatedSelection(missing_values="ignore")"#));
    assert!(fixed.contains(
        r#"b = SmartCorrelatedSelection(selection_method="missing_values", missing_values="ignore")"#
    ));
    assert!(check("smart-corr-missing-values-raise", &fixed).is_empty());
}

#[test]
fn smart_corr_model_performance_no_estimator_handles_missing_and_none() {
    let source = r#"from feature_engine.selection import SmartCorrelatedSelection

a = SmartCorrelatedSelection(selection_method="model_performance")
b = SmartCorrelatedSelection(selection_method="model_performance", estimator=None)
ok1 = SmartCorrelatedSelection(selection_method="model_performance", estimator=rf)
ok2 = SmartCorrelatedSelection(selection_method="variance")
ok3 = SmartCorrelatedSelection(selection_method="model_performance", **kwargs)
"#;
    let diags = check("smart-corr-model-performance-no-estimator", source);
    assert_eq!(diags.len(), 2);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}
