//! Focused `sklearn` cases: the spec examples and the variants that the golden samples do not reach.

use std::path::Path;

use xpx::registry::RuleSet;

fn rule_set(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("sklearn/{rule}")], &[]).expect("rule must be registered")
}

/// The source text that each diagnostic marks.
fn marked<'s>(rule: &str, source: &'s str) -> Vec<&'s str> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.syntax_error.is_none(), "invalid sample: {source}");
    result
        .diagnostics
        .iter()
        .map(|d| &source[usize::from(d.range.start())..usize::from(d.range.end())])
        .collect()
}
#[test]
fn pairwise_distance_reduction_is_narrow_and_never_fixes() {
    let source = r#"from sklearn.metrics import pairwise_distances as dist
from sklearn.metrics.pairwise import euclidean_distances as euclid
import sklearn.metrics.pairwise as pair
import numpy as np
a = dist(X, Y).argmin(axis=1)
b = dist(X, Y, metric="euclidean").argmin(0)
c = euclid(X, Y).min(axis=0)
d = pair.euclidean_distances(X, Y).min(1)
dist(X).min(1)
dist(X, None).min(1)
dist(*args).min(1)
dist(X, Y, **kw).min(1)
dist(X, Y, metric=metric).min(1)
dist(X, Y, metric="euclidean", **kw).min(1)
dist(X, Y, metric="euclidean", n_jobs=1).min(1)
dist(X, Y, metric="cosine").min(1)
dist(X, Y, n_jobs=1).min(1)
euclid(X, Y, metric="euclidean").min(1)
euclid(X, Y, squared=True).min(1)
dist(X, Y).min()
dist(X, Y).min(-1)
dist(X, Y).min(True)
dist(X, Y).min(axis=axis)
dist(X, Y).min(axis=1, keepdims=True)
dist(X, Y).min(*args)
dist(X, Y).min(**kw)
dist(X, Y).max(1)
np.min(dist(X, Y), axis=1)
abs(dist(X, Y)).min(1)
"#;
    let rule = "pairwise-distance-reduction";
    assert_eq!(
        marked(rule, source),
        [
            "dist(X, Y).argmin(axis=1)",
            "dist(X, Y, metric=\"euclidean\").argmin(0)",
            "euclid(X, Y).min(axis=0)",
            "pair.euclidean_distances(X, Y).min(1)",
        ]
    );
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    for diagnostic in &result.diagnostics[2..] {
        assert!(diagnostic.message.contains("Minimum values can differ"));
        assert!(diagnostic.message.contains("exact zeros"));
        assert!(diagnostic.message.contains("dtype"));
    }
    assert_eq!(fixed(rule, source), source);
    let shadowed =
        "from sklearn.metrics import pairwise_distances as dist\ndist = other\ndist(X, Y).min(1)\n";
    assert_eq!(marked(rule, shadowed), [] as [&str; 0]);
}

#[test]
fn cross_val_predict_rejects_direct_rolling_splits() {
    let source = r"from sklearn.model_selection import TimeSeriesSplit as Rolling, cross_val_predict as oof, KFold, cross_validate
import sklearn.model_selection as ms
oof(m, X, y, cv=Rolling(n_splits=3, gap=1))
oof(m, X, y, cv=Rolling(3).split(X))
ms.cross_val_predict(m, X, cv=ms.TimeSeriesSplit())
ms.cross_val_predict(m, X, cv=ms.TimeSeriesSplit().split(X, y))
cross_validate(m, X, y, cv=Rolling(3))
oof(m, X, cv=KFold(3))
oof(m, X, cv=folds)
oof(m, X, cv=splitter.split(X))
oof(m, X, cv=list(Rolling().split(X)))
oof(m, X, cv=Rolling)
oof(m, X, **opts)
oof(*args, cv=Rolling())
oof(m, X, cv=Rolling(), **opts)
oof(m, X, cv=Rolling(*args))
oof(m, X, cv=Rolling(**opts))
oof(m, X, cv=Rolling().split(*args))
oof(m, X, cv=Rolling().split(X, **opts))
def shadow_predict(oof):
    oof(m, X, cv=Rolling())
def shadow_split(Rolling):
    oof(m, X, cv=Rolling())
def shadow_module(ms):
    ms.cross_val_predict(m, X, cv=ms.TimeSeriesSplit())
";
    let rule = "cross-val-predict-time-series-split";
    assert_eq!(
        marked(rule, source),
        [
            "cv=Rolling(n_splits=3, gap=1)",
            "cv=Rolling(3).split(X)",
            "cv=ms.TimeSeriesSplit()",
            "cv=ms.TimeSeriesSplit().split(X, y)",
        ]
    );
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.message.contains("cross_validate"))
    );
}

#[test]
fn rolling_split_expected_errors_are_not_reported() {
    let source = r"import pytest
from sklearn.model_selection import TimeSeriesSplit, cross_val_predict
cross_val_predict(model, X, y, cv=TimeSeriesSplit(3))
with pytest.raises(ValueError, match='cross_val_predict only works for partitions'):
    cross_val_predict(model, X, y, cv=TimeSeriesSplit(3))
with pytest.raises(ValueError):
    cross_val_predict(model, X, y, cv=TimeSeriesSplit(3).split(X))
with some_context():
    cross_val_predict(model, X, y, cv=TimeSeriesSplit(3))
";
    assert_eq!(
        marked("cross-val-predict-time-series-split", source),
        ["cv=TimeSeriesSplit(3)", "cv=TimeSeriesSplit(3)"]
    );
}

#[test]
fn rolling_split_rebound_imports_are_not_assumed_to_be_sklearn() {
    let rule = "cross-val-predict-time-series-split";
    for source in [
        "from sklearn.model_selection import TimeSeriesSplit, cross_val_predict\nTimeSeriesSplit = factory\ncross_val_predict(m, X, cv=TimeSeriesSplit())\n",
        "from sklearn.model_selection import TimeSeriesSplit, cross_val_predict\ncross_val_predict = other\ncross_val_predict(m, X, cv=TimeSeriesSplit())\n",
        "import sklearn.model_selection as ms\nms = other\nms.cross_val_predict(m, X, cv=ms.TimeSeriesSplit())\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn logistic_cv_defaults_preserve_native_attributes() {
    let source = r#"from sklearn.linear_model import LogisticRegressionCV as CV
CV(cv=2).fit(X, y)
CV(l1_ratios=(1,))
CV(use_legacy_attributes=True)
CV(penalty="l2", scoring="accuracy", use_legacy_attributes=False)
CV(penalty="l1", l1_ratios=(1,), scoring="accuracy")
CV(scoring=None)
CV(scoring="neg_log_loss")
CV(scoring="accuracy", use_legacy_attributes=False)
CV(**opts)
CV(penalty="l1", **opts)
CV(*args)
def shadowed(CV):
    CV()
"#;
    let rule = "deprecated-in-sklearn";
    assert_eq!(
        marked(rule, source),
        [
            "CV(cv=2)",
            "CV(l1_ratios=(1,))",
            "CV(use_legacy_attributes=True)",
            "penalty=\"l2\"",
            "CV(penalty=\"l2\", scoring=\"accuracy\", use_legacy_attributes=False)",
            "penalty=\"l1\"",
            "penalty=\"l1\"",
            "CV(*args)"
        ]
    );
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(
        result.diagnostics[0]
            .message
            .contains("default scoring changes")
    );
    assert!(result.diagnostics[4].message.contains("l1_ratios"));
    assert!(!result.diagnostics[4].message.contains("scoring"));
    assert!(result.diagnostics.last().unwrap().fix.is_none());
    assert_eq!(
        xpx::diagnostic::apply_fixes(source, &result.diagnostics, false).1,
        0
    );
    let output = fixed(rule, source);
    assert!(output.contains("CV(cv=2, l1_ratios=(0,), scoring=\"accuracy\").fit(X, y)"));
    assert!(
        output.contains("CV(l1_ratios=(0,), scoring=\"accuracy\", use_legacy_attributes=False)")
    );
    assert!(output.contains("CV(use_legacy_attributes=True)"));
    assert!(output.contains("CV(penalty=\"l1\", **opts)"));
}

#[test]
fn logistic_cv_defaults_fix_keeps_comments_and_trailing_commas() {
    let source = "from sklearn.linear_model import LogisticRegressionCV as CV\nCV(cv=2,)\nCV(\n    cv=3,  # retain comment\n)\n";
    let output = fixed("deprecated-in-sklearn", source);
    assert!(output.contains("CV(cv=2, l1_ratios=(0,), scoring=\"accuracy\")"));
    assert!(output.contains("# retain comment"));
    assert_eq!(marked("deprecated-in-sklearn", &output), [] as [&str; 0]);
}

#[test]
fn rolling_origin_requires_a_prefix_of_the_same_rows() {
    let source = "
import sklearn
import numpy as arrays
def folds(rows, k):
    blocks = arrays.array_split(rows, k + 1)
    other = arrays.array_split(data, k + 1)
    return [(rows[:blocks[i][0]], blocks[i]) for i in range(1, k + 1)]
def shadowed(arrays, rows):
    blocks = arrays.array_split(rows, k + 1)
    return rows[:blocks[i][0]]
";
    assert_eq!(
        marked("array-split-rolling-origin", source),
        ["arrays.array_split(rows, k + 1)"]
    );
}

fn fixed(rule: &str, source: &str) -> String {
    let rules = rule_set(rule);
    let path = Path::new("sample.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    let (output, _) = xpx::diagnostic::apply_fixes(source, &result.diagnostics, true);
    assert!(
        xpx::check_source(&output, path, &rules)
            .syntax_error
            .is_none(),
        "{output}"
    );
    output
}

#[test]
fn ranking_and_losses_use_different_probability_shapes() {
    let source = "
import sklearn.metrics as m
m.log_loss(y_test, model.predict(X_test))
m.roc_auc_score(y_test, model.predict_proba(X_test))
m.brier_score_loss(y, clf.predict(X))
m.det_curve(y, clf.predict_proba(X))
m.roc_curve(y, clf.predict_proba(X)[:, 0], pos_label=0)
m.make_scorer(m.average_precision_score,)
";
    let rule = "auc-from-labels";
    let output = fixed(rule, source);
    assert!(output.contains("m.log_loss(y_test, model.predict_proba(X_test))"));
    assert!(output.contains("m.brier_score_loss(y, clf.predict_proba(X)[:, 1])"));
    assert!(output.contains("m.det_curve(y, clf.predict_proba(X)[:, 1])"));
    assert!(output.contains(r#"response_method=("decision_function", "predict_proba")"#));
    assert_eq!(
        marked(rule, &output),
        [
            "m.roc_auc_score(y_test, model.predict_proba(X_test))",
            "m.roc_curve(y, clf.predict_proba(X)[:, 0], pos_label=0)"
        ]
    );
}

#[test]
fn native_boosters_and_neural_networks_can_predict_scores() {
    for setup in [
        "import xgboost as xgb\nmodel = xgb.train(params, d)",
        "import tensorflow.keras",
    ] {
        let source = format!(
            "from sklearn.metrics import roc_auc_score\n{setup}\np = model.predict(X)\nroc_auc_score(y, p)\nroc_auc_score(y, model.predict(X))"
        );
        assert_eq!(marked("auc-from-labels", &source), [""; 0]);
    }
}

#[test]
fn removed_column_transformer_keyword_respects_aliases_and_shadowing() {
    let source = r#"
from sklearn.compose import ColumnTransformer as CT
CT(transformers, remainder="passthrough", force_int_remainder_cols=False)
def custom(CT):
    return CT(force_int_remainder_cols=True)
"#;
    assert_eq!(
        fixed("column-transformer-removed", source),
        source.replace(", force_int_remainder_cols=False", "")
    );
}

#[test]
fn pipeline_wraps_the_selector_before_cross_validation() {
    let source = "
from sklearn.model_selection import cross_val_score
X_picked = selector.fit_transform(X, y)
scores = cross_val_score(model, X_picked, y, cv=5)
";
    let output = fixed("cross-val-on-fitted-data", source);
    assert!(output.contains("from sklearn.pipeline import make_pipeline"));
    assert!(output.contains("pipeline = make_pipeline(selector, model)\nscores = cross_val_score(pipeline, X, y, cv=5)"),"{output}");
}

#[test]
fn validation_excludes_unsupervised_steps_and_under_samplers() {
    let source = "
from sklearn.model_selection import learning_curve as curve, RandomizedSearchCV
curve(model, selector.fit_transform(X, y), y)
curve(model, scaler.fit_transform(X, y), y)
curve(model, selector.fit_transform(X, None), y)
sampler = TomekLinks()
xs, ys = sampler.fit_resample(X, y)
curve(model, xs, ys)
search = RandomizedSearchCV(model, params)
more, labels = EditedNearestNeighbours().fit_resample(X, y)
search.fit(more, labels)
";
    assert_eq!(
        marked("cross-val-on-fitted-data", source),
        [
            "curve(model, selector.fit_transform(X, y), y)",
            "more, labels = EditedNearestNeighbours().fit_resample(X, y)"
        ]
    );
}

#[test]
fn merge_distinct_scores_for_matching_folds() {
    let source = r#"
from sklearn.model_selection import cross_val_score
accuracy = cross_val_score(model, X, y, cv=5, scoring="accuracy")
precision = cross_val_score(model, X, y, cv=5, scoring="precision")
"#;
    let output = fixed("cross-val-score-per-metric", source);
    assert!(
        output.contains(
            r#"scores = cross_validate(model, X, y, cv=5, scoring=["accuracy", "precision"])
accuracy, precision = scores["test_accuracy"], scores["test_precision"]"#
        ),
        "{output}"
    );
}

#[test]
fn explicit_and_default_scoring_in_either_order() {
    let source = "
from sklearn.model_selection import cross_val_score as score
a = score(m, X, y, scoring='recall')
b = score(m, X, y)
c = score(m, X, y, cv=k)
d = score(m, X, y, cv=k, scoring='precision')
e = score(m, X, y, cv=j)
";
    assert_eq!(
        marked("cross-val-score-per-metric", source),
        ["score(m, X, y, scoring='recall')", "score(m, X, y, cv=k)"]
    );
}

#[test]
fn deprecated_models_and_criteria() {
    let source = r#"
from sklearn.linear_model import LogisticRegression
from sklearn.svm import SVC
from sklearn.tree import DecisionTreeRegressor
model = LogisticRegression(penalty="l1", solver="liblinear", n_jobs=-1)
svm = SVC(probability=True, random_state=0).fit(X_train, y_train)
tree = DecisionTreeRegressor(criterion="friedman_mse", random_state=0)
"#;
    let output = fixed("deprecated-in-sklearn", source);
    assert!(output.contains("from sklearn.calibration import CalibratedClassifierCV"));
    assert!(
        output.contains(
            r#"model = LogisticRegression(l1_ratio=1, solver="liblinear")
svm = CalibratedClassifierCV(SVC(), ensemble=False).fit(X_train, y_train)
tree = DecisionTreeRegressor(criterion="squared_error", random_state=0)"#
        ),
        "{output}"
    );
}

#[test]
fn deprecated_dynamic_and_compatibility_variants() {
    let source = "
import sklearn.svm as svm
from sklearn.linear_model import PassiveAggressiveRegressor, PassiveAggressiveClassifier, enet_path
import sklearn.utils.extmath
svm.SVC(probability=flag)
if sklearn_version < limit:
    svm.SVC(probability=True)
try:
    svm.NuSVC(probability=flag)
except (TypeError, ValueError):
    pass
PassiveAggressiveClassifier(C=2)
PassiveAggressiveRegressor(loss='epsilon_insensitive')
enet_path(X, y, n_alphas=3, # comment
          alphas=None)
sklearn.utils.extmath.stable_cumsum(values)
";
    let rule = "deprecated-in-sklearn";
    assert_eq!(
        marked(rule, source),
        [
            "svm.SVC(probability=flag)",
            "PassiveAggressiveClassifier(C=2)",
            "PassiveAggressiveRegressor(loss='epsilon_insensitive')",
            "n_alphas=3",
            "sklearn.utils.extmath.stable_cumsum(values)"
        ]
    );
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn version_sensitive_replacements_require_unsafe_fixes() {
    let source = "
from sklearn.manifold import MDS
from sklearn.linear_model import LogisticRegression, lasso_path
MDS(dissimilarity='precomputed')
LogisticRegression(penalty=None)
lasso_path(X, y, n_alphas=5, alphas=None)
";
    let rule = "deprecated-in-sklearn";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert_eq!(
        xpx::diagnostic::apply_fixes(source, &result.diagnostics, false).0,
        source
    );
    let output = fixed(rule, source);
    assert!(output.contains("MDS(metric='precomputed', init=\"random\")"));
    assert!(output.contains("import numpy as np"));
    assert!(output.contains("LogisticRegression(C=np.inf)"));
    assert!(output.contains("lasso_path(X, y, alphas=5)"));
}

#[test]
fn metric_keywords_and_plot_options_require_newer_sklearn() {
    let source = "
from sklearn.metrics import log_loss, PrecisionRecallDisplay as Display
loss = log_loss(y_test, y_pred=proba)
Display(p, r, estimator_name='model').plot(color='blue', ax=ax, lw=2)
Display.from_predictions(y, y_pred=p, **opts)
";
    let rule = "deprecated-metric-api";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert_eq!(
        xpx::diagnostic::apply_fixes(source, &result.diagnostics, false).0,
        source
    );
    let output = fixed(rule, source);
    assert!(output.contains("loss = log_loss(y_test, y_proba=proba)"));
    assert!(
        output.contains(
            "Display(p, r, name='model').plot(ax=ax, curve_kwargs={\"color\": 'blue', \"lw\": 2})"
        ),
        "{output}"
    );
    assert!(output.contains("Display.from_predictions(y, y_score=p, **opts)"));
}

#[test]
fn metric_conflicts_keep_the_diagnostic_without_duplicate_keywords() {
    let source = "
from sklearn.metrics.cluster import entropy as old
from sklearn.metrics import PrecisionRecallDisplay as D
D.from_predictions(y, y_pred=p, y_score=q)
D.from_estimator(m, X, y, color='red', curve_kwargs={})
D(p, r, name='x', estimator_name='y')
";
    let rule = "deprecated-metric-api";
    assert_eq!(marked(rule, source).len(), 3);
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn split_then_fit_selector_or_sampler() {
    let source = "
from sklearn.model_selection import train_test_split
X = selector.fit_transform(X, y)
X_train, X_test, y_train, y_test = train_test_split(X, y, random_state=0)
more, labels = SMOTE().fit_resample(data, target)
a, b, c, d = train_test_split(more, labels)
";
    let output = fixed("fit-before-split", source);
    assert!(output.contains("X_train, X_test, y_train, y_test = train_test_split(X, y, random_state=0)\nX_train = selector.fit_transform(X_train, y_train)\nX_test = selector.transform(X_test)"),"{output}");
    assert!(
        output.contains(
            "a, b, c, d = train_test_split(data, target)\na, c = SMOTE().fit_resample(a, c)"
        ),
        "{output}"
    );
}

#[test]
fn leakage_tracks_the_frame_target_and_split() {
    let source = "
from sklearn.model_selection import train_test_split as split
means = df.groupby('city')['label'].transform('mean')
other = df.groupby('city')['other'].transform('mean')
columns = df.corr()['label'].abs().head(3).index
y = df['label'].values
split(df[columns], y)
";
    assert_eq!(
        marked("fit-before-split", source),
        [
            "df.groupby('city')['label'].transform('mean')",
            "columns = df.corr()['label'].abs().head(3).index"
        ]
    );
}

#[test]
fn moving_a_fit_keeps_the_trailing_comment_and_constructor() {
    let source = "
from sklearn.model_selection import train_test_split
def run(X, y):
    chosen = SelectKBest(k=2).fit_transform(X, y)  # select two
    train, test, yt, yv = train_test_split(chosen, y)
";
    let output = fixed("fit-before-split", source);
    assert!(output.contains("# select two"));
    assert!(output.contains("train_test_split(X, y)\n    transformer = SelectKBest(k=2)\n    train = transformer.fit_transform(train, yt)"),"{output}");
}

#[test]
fn fitting_a_model_on_test_is_an_error_and_transforming_has_a_fix() {
    use xpx::registry::Severity::{Error, Warning};
    let source = "
from sklearn.linear_model import LogisticRegression
model = LogisticRegression().fit(X_test, y_test)
X_test = scaler.fit_transform(X_test)
selector.fit_transform(df_validation, y_val)
model.partial_fit(holdout, y)
";
    let rule = "fit-on-test";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.severity)
            .collect::<Vec<_>>(),
        [Error, Warning, Warning, Error]
    );
    let output = fixed(rule, source);
    assert!(output.contains("LogisticRegression().fit(X_test, y_test)"));
    assert!(output.contains("X_test = scaler.transform(X_test)"));
    assert!(output.contains("selector.transform(df_validation)"));
}

#[test]
fn test_like_strings_mixed_inputs_and_binarizers_are_excluded() {
    let source = "
from sklearn.preprocessing import LabelBinarizer as LB, LabelEncoder
binarizer = LB()
binarizer.fit(y_test)
plot(LabelEncoder().fit_transform(y_test))
model.fit(frame['test'], labels)
model.fit(X_train_and_test, labels)
model.fit(X_all_test, labels)
model.fit(latest, labels)
permutation_importance.fit(X_test, y_test)
scaler.fit_transform(df[cont_val])
scaler.fit_transform(X_valid)
model.partial_fit(np.r_[train, test], y)
";
    assert_eq!(
        marked("fit-on-test", source),
        ["scaler.fit_transform(X_valid)"]
    );
}

#[test]
fn transform_fixes_keep_parenthesized_receivers() {
    let source = "
import sklearn
(scaler if flag else other).fit_transform(X_test)
(selector if flag else other).fit_transform(X_test, y_test)
";
    let output = fixed("fit-on-test", source);
    assert!(
        output.contains("(scaler if flag else other).transform(X_test)"),
        "{output}"
    );
    assert!(
        output.contains("(selector if flag else other).transform(X_test)"),
        "{output}"
    );
}

#[test]
fn fit_params_preserves_possible_conflicts() {
    let source = r#"from sklearn import model_selection as ms
scores = ms.cross_val_score(model, X, y, fit_params={"sample_weight": w})
ms.cross_validate(m, X, y, fit_params=w, params=p)
ms.validation_curve(m, X, y, fit_params=w, **opts)
ms.permutation_test_score(m, X, y, fit_params=w)
ms.HalvingRandomSearchCV(m, grid, fit_params=None)
def run(ms):
    ms.cross_validate(m, fit_params=w)
"#;
    assert_eq!(marked("fit-params-keyword", source).len(), 5);
    let output = fixed("fit-params-keyword", source);
    assert!(output.contains(r#"y, params={"sample_weight": w}"#));
    assert!(output.contains("y, params=w)"));
    assert!(output.contains("HalvingRandomSearchCV(m, grid)"));
    assert_eq!(output.matches("fit_params=").count(), 3);
}

#[test]
fn graphical_lasso_requires_writing_back_to_the_same_matrix() {
    let source = "
import sklearn
import numpy as arrays
for i in indices:
    gram = covariance[other][:, other]
    copy = covariance[arrays.ix_(other, other)]
    wrong = sample[other][:, other]
    wrong = covariance[arrays.ix_(other, cols)]
    covariance[i, other] = covariance[other, i] = gram @ beta
";
    assert_eq!(
        marked("graphical-lasso-loop", source),
        [
            "covariance[other][:, other]",
            "covariance[arrays.ix_(other, other)]"
        ]
    );
}

#[test]
fn ignored_groups_fix_only_unambiguous_splitters() {
    let source = "
from sklearn.model_selection import cross_val_score, GridSearchCV, PredefinedSplit, KFold
scores = cross_val_score(model, X, y, groups=patient_id, cv=5)
cross_val_score(model, X, y, groups=g, cv=PredefinedSplit(ids))
cross_val_score(model, X, y, groups=g, **kw)
GridSearchCV(m, grid, cv=KFold()).fit(X, y, groups=g)
GridSearchCV(m, grid).fit(X, y, groups=None)
KFold().split(X, groups=g)
";
    assert_eq!(marked("groups-ignored", source).len(), 4);
    let output = fixed("groups-ignored", source);
    assert!(output.lines().any(
        |line| line.starts_with("from sklearn.model_selection import ")
            && line.contains("GroupKFold")
    ));
    assert!(output.contains("groups=patient_id, cv=GroupKFold(n_splits=5)"));
    assert_eq!(marked("groups-ignored", &output).len(), 3);
}

#[test]
fn leave_one_out_changes_only_implicit_regression_scores() {
    let source = "
from sklearn.model_selection import cross_val_score, LeaveOneOut as LOO
from sklearn.linear_model import Ridge
from sklearn.feature_selection import RFECV
scores = cross_val_score(Ridge(), X, y, cv=LOO())
RFECV(est, scoring='roc_auc_ovr', cv=LOO())
cross_val_score(est, X, y, cv=LOO(), scoring='r2')
cross_val_score(Ridge(), X, y, cv=LOO(), **opts)
cross_val_score(Ridge(), X, y, cv=LOO(), scoring='accuracy')
";
    assert_eq!(marked("leave-one-out-score", source).len(), 3);
    let output = fixed("leave-one-out-score", source);
    assert!(output.contains(r#"cv=LOO(), scoring="neg_mean_squared_error")"#));
    assert_eq!(marked("leave-one-out-score", &output).len(), 2);
}

#[test]
fn accuracy_unwraps_numpy_arrays_and_rejects_unrelated_comparisons() {
    let source = "
import sklearn
import numpy as np
score = float(np.mean(np.asarray(y_true) == np.asarray(y_pred)))
np.mean(preds == truth)
np.mean(grid == other)
np.mean(labels == truth, axis=1)
def f(np):
    return np.mean(y == yhat)
";
    assert_eq!(marked("manual-accuracy", source).len(), 2);
    let output = fixed("manual-accuracy", source);
    assert!(output.contains("from sklearn.metrics import accuracy_score"));
    assert!(output.contains("score = float(accuracy_score(y_true, y_pred))"));
}

#[test]
fn bootstrap_links_the_sample_to_the_fit() {
    let source = "
from sklearn.utils import resample
for b in range(200):
    idx = rng.choice(len(y), len(y))
    models.append(clone(est).fit(X[idx], y[idx]))
for _ in range(n):
    xb, yb = resample(x, y)
    model.fit(xb, yb)
for _ in range(n):
    boot = df.sample(replace=True)
    model.fit(boot[cols], y)
for _ in range(n):
    idx = rng.integers(n)
    model.fit(X[other], y)
";
    assert_eq!(marked("manual-bootstrap-loop", source).len(), 3);
}

#[test]
fn manual_cv_distinguishes_training_windows_sweeps_and_pruning() {
    let source = "
from sklearn.model_selection import cross_validate
for tr, te in splitter.split(X, y):
    pipe.fit(X[tr], y[tr])
    scores.append(pipe.score(X[te], y[te]))
for tr, te in WalkForward(expand_train=True).split(X):
    pipe.fit(X[tr], y[tr])
for tr, te in folds:
    pipe.fit(X[tr], y[tr])
    trial.report(pipe.score(X[te], y[te]), step)
while active:
    est.fit(df.loc[:end])
    est.predict(test)
for p in grid:
    est.set_params(**p)
    cross_validate(est, X, y)
for p in grid:
    cross_validate(est, X, y, scoring=p)
";
    let hits = marked("manual-cv-loop", source);
    assert_eq!(hits.len(), 3);
    assert!(hits[0].starts_with("for tr, te in splitter"));
    assert!(hits[1].starts_with("while active"));
    assert!(hits[2].contains("set_params"));
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set("manual-cv-loop"));
    assert_eq!(
        result.diagnostics[1].message,
        "Use a time-aware splitter with cross_validate for these training and validation windows."
    );
    assert_eq!(
        result.diagnostics[2].message,
        "This loop runs cross-validation for each parameter value. Use GridSearchCV or RandomizedSearchCV."
    );
    assert_eq!(fixed("manual-cv-loop", source), source);
}

#[test]
fn manual_cv_fold_advice_distinguishes_scores_and_predictions() {
    let source = r"from sklearn.model_selection import TimeSeriesSplit as Rolling, KFold, cross_val_predict
for tr, te in Rolling(3).split(X):
    model.fit(X[tr], y[tr])
    scores.append(model.score(X[te], y[te]))
for tr, te in KFold(3).split(X):
    model.fit(X[tr], y[tr])
    scores.append(model.score(X[te], y[te]))
for tr, te in folds:
    model.fit(X[tr], y[tr])
    scores.append(model.score(X[te], y[te]))
for tr, te in Rolling(3).split(X):
    scores.append(model.score(X[te], y[te]))
for tr, te in WalkForward(expand_train=True).split(X):
    model.fit(X[tr], y[tr])
for tr, te in folds:
    model.fit(X[tr], y[tr])
    trial.should_prune()
for tr, te in folds:
    model.fit(X[tr], y[tr])
    model.partial_fit(X[tr], y[tr])
for tr, te in folds:
    model.fit(X[tr], y[tr])
    model.conformalize(X[te], y[te])
for tr, te in folds:
    model.fit(X[tr], y[tr])
    model.fit_conformalize(X[te], y[te])
cross_val_predict(model, X, y)
";
    let rules = rule_set("manual-cv-loop");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none());
    assert_eq!(result.diagnostics.len(), 3);
    let expected = [
        "for tr, te in Rolling(3).split(X):",
        "for tr, te in KFold(3).split(X):",
        "for tr, te in folds:",
    ];
    for (diagnostic, header) in result.diagnostics.iter().zip(expected) {
        let marked =
            &source[usize::from(diagnostic.range.start())..usize::from(diagnostic.range.end())];
        assert_eq!(
            marked,
            format!(
                "{header}\n    model.fit(X[tr], y[tr])\n    scores.append(model.score(X[te], y[te]))"
            )
        );
        assert_eq!(
            diagnostic.message,
            "Use cross_validate for fold scores. Use cross_val_predict for out-of-fold predictions only when every row is tested exactly once."
        );
        assert!(diagnostic.fix.is_none());
    }
    for unsafe_fixes in [false, true] {
        let (output, _) = xpx::diagnostic::apply_fixes(source, &result.diagnostics, unsafe_fixes);
        assert_eq!(output, source);
    }
}

#[test]
fn feature_perturbations_match_the_evaluated_frame() {
    let source = "
import sklearn
for j in columns:
    rng.shuffle(X[:, j])
    other[:, j] = rng.permutation(other[:, j])
    drops.append(model.predict(X))
for v in grid:
    X[:, 0] = v
    est.predict_proba(X)
for col in features:
    est.fit(df.drop([col], axis=1), y)
for group in groups:
    est.fit(df.drop(columns=group), y)
for col in features:
    est.fit(df.drop(columns=[col]), df[col])
";
    let hits = marked("manual-importance-loop", source);
    assert_eq!(hits.len(), 4);
    assert_eq!(&hits[..2], ["rng.shuffle(X[:, j])", "X[:, 0] = v"]);
    assert_eq!(fixed("manual-importance-loop", source), source);
}

#[test]
fn precision_requires_matching_class_labels() {
    let source = "
import sklearn
import numpy as np
n1 = np.count_nonzero(y_pred == 1)
q1 = np.count_nonzero((y_true == 1) & (y_pred == 1)) / n1
q2 = np.sum((yt == k) & (yp == k)) / n
q3 = np.sum((yt == 0) & (yp == 1)) / n
q4 = np.sum((yt == k) | (yp == k)) / n
";
    assert_eq!(
        marked("manual-precision", source),
        [
            "np.count_nonzero((y_true == 1) & (y_pred == 1)) / n1",
            "np.sum((yt == k) & (yp == k)) / n"
        ]
    );
}

#[test]
fn standardization_requires_a_std_call_and_a_matching_scale() {
    let source = "
import sklearn
import numpy as np
def scale_x(x):
    mean = np.mean(x, axis=0)
    scale = np.std(x, axis=0)
    scale = np.where(scale > 1e-12, scale, 1.0)
    other = np.where(scale > 0, scale, 1)
    return (x - mean) / np.where(scale > tol, scale, 1)
def separate(x):
    return (x - mean) / np.where(scale > tol, scale, 1)
";
    assert_eq!(
        marked("manual-standardization", source),
        [
            "scale = np.where(scale > 1e-12, scale, 1.0)",
            "(x - mean) / np.where(scale > tol, scale, 1)"
        ]
    );
}

#[test]
fn routing_observes_file_configuration_and_local_requests() {
    let source = r#"
import sklearn
from sklearn.model_selection import cross_validate, GroupKFold
sklearn.set_config(enable_metadata_routing=enabled)
def run():
    cross_validate(m, X, y, groups=g, cv=GroupKFold())
    cross_validate(m, X, y, groups=g, **kw)
    cross_validate(m, X, y, params={"groups": g}, cv=GroupKFold())
    cross_validate(m, X, y, params={})
    cross_validate(m, X, y, params=weights)
    pipe.fit(X, y, model__weight=w)
def requested():
    model = LogisticRegression().set_fit_request(sample_weight=True)
    cross_validate(model, X, y, params={"sample_weight": w})
"#;
    let rule = "metadata-routing";
    assert_eq!(marked(rule, source).len(), 4);
    let output = fixed(rule, source);
    assert!(output.contains(r#"params={"groups": g}, cv=GroupKFold()"#));
    assert_eq!(marked(rule, &output).len(), 3);
    assert_eq!(
        marked(
            rule,
            "import sklearn\nsklearn.set_config(enable_metadata_routing=False)\nm.set_partial_fit_request(sample_weight=True)"
        ),
        ["m.set_partial_fit_request(sample_weight=True)"]
    );
}

#[test]
fn metric_swaps_preserve_keywords_and_distinguish_severities() {
    use xpx::registry::Severity::{Error, Warning};
    let source = "
from sklearn.metrics import precision_score, recall_score, log_loss, roc_auc_score
precision = precision_score(y_pred, y_test)
recall_score(YHat, targets, average='macro')
log_loss(m.predict_proba(X)[:, 1], labels, normalize=True)
roc_auc_score(pred_score, y)
recall_score(pred_score, y)
precision_score(y_pred, y_val_pred)
";
    let rule = "metric-arguments-swapped";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.severity)
            .collect::<Vec<_>>(),
        [Error, Warning, Error, Error]
    );
    let output = fixed(rule, source);
    assert!(output.contains("precision = precision_score(y_test, y_pred)"));
    assert!(output.contains("recall_score(targets, YHat, average='macro')"));
    assert!(output.contains("log_loss(labels, m.predict_proba(X)[:, 1], normalize=True)"));
    assert_eq!(marked(rule, &output), [] as [&str; 0]);
}

#[test]
fn group_splitters_require_groups_unless_arguments_can_provide_them() {
    let source = "
from sklearn.model_selection import GridSearchCV, GroupKFold, cross_validate
from sklearn.feature_selection import RFECV
search = GridSearchCV(model, grid, cv=GroupKFold(n_splits=5))
search.fit(X, y)
selector = RFECV(model, cv=GroupKFold())
selector.fit(X)
splitter = GroupKFold()
splitter.split(X)
splitter.split(X, *labels)
cross_validate(est, X, y, cv=splitter, params=kwargs)
cross_validate(est, X, y, cv=splitter, **kwargs)
search.fit(X, y, groups=patient_id)
";
    assert_eq!(
        marked("missing-groups", source),
        ["search.fit(X, y)", "selector.fit(X)", "splitter.split(X)"]
    );
}

#[test]
fn random_state_skips_inspection_and_respects_seed_sources() {
    let rule = "missing-random-state";
    let source = "
from sklearn.model_selection import train_test_split, KFold
from sklearn.ensemble import RandomForestClassifier as Forest
X_train, X_test, y_train, y_test = train_test_split(X, y, test_size=0.2)
model = Forest()
Forest().get_params()
isinstance(Forest(), Forest)
KFold(*args, shuffle=True)
train_test_split(X, y)
";
    assert_eq!(
        marked(rule, source),
        ["train_test_split(X, y, test_size=0.2)", "Forest()"]
    );
    let output = fixed(rule, source);
    assert!(output.contains("test_size=0.2, random_state=0)"));
    assert!(output.contains("model = Forest(random_state=0)"));
    for seed in [
        "import numpy as arrays\narrays.random.seed(0)",
        "from utils import fix_rng_seed\nfix_rng_seed(1)",
        "trainer.seed_everything(1)",
    ] {
        assert_eq!(marked(rule, &format!("{source}{seed}")), [] as [&str; 0]);
    }
    for seed in [
        "from tensorflow.random import set_seed\nset_seed(0)",
        "def set_seed(x): pass\nset_seed(0)",
    ] {
        assert_eq!(marked(rule, &format!("{source}{seed}")).len(), 2);
    }
}

#[test]
fn pandas_output_distinguishes_local_requests_from_global_configuration() {
    let rule = "pandas-output-sparse";
    let source = r#"
from sklearn.preprocessing import OneHotEncoder as Encoder
from sklearn.pipeline import make_union
encoder = Encoder(handle_unknown="ignore")
encoder.set_output(transform="pandas")
make_union(Encoder(sparse=True)).set_output(transform="pandas")
Encoder(sparse_output=False).set_output(transform="pandas")
Encoder(**kw).set_output(transform="pandas")
"#;
    assert_eq!(marked(rule, source).len(), 2);
    assert_eq!(fixed(rule, source), source);
    let global = r#"
from sklearn import set_config
from sklearn.preprocessing import OneHotEncoder
set_config(transform_output="pandas")
OneHotEncoder(handle_unknown="ignore")
OneHotEncoder(sparse=True)
OneHotEncoder(sparse_output=True)
OneHotEncoder(sparse=True, sparse_output=True)
OneHotEncoder(sparse_output=flag)
"#;
    let output = fixed(rule, global);
    assert!(output.contains(r#"OneHotEncoder(handle_unknown="ignore", sparse_output=False)"#));
    assert_eq!(output.matches("sparse_output=False").count(), 4);
    assert_eq!(marked(rule, &output), [] as [&str; 0]);
}

#[test]
fn pinball_bounds_repeat_the_quantile() {
    let source = "
import sklearn
from scipy.optimize import linprog as solve
result = solve(-y, A_eq=np.vstack((np.ones(y.size), x.T)), b_eq=np.zeros(x.shape[1] + 1),
                 bounds=(p - 1, p))
coef = -result.eqlin.marginals
solve(cost, bounds=(p - 1, q))
solve(cost, bounds=(p - 2, p))
model = QuantileRegressor(quantile=p, alpha=0.0, solver='highs').fit(x, y)
def shadowed(solve):
    return solve(-y, bounds=(p - 1, p))
";
    assert_eq!(
        marked("pinball-linprog", source),
        [
            "solve(-y, A_eq=np.vstack((np.ones(y.size), x.T)), b_eq=np.zeros(x.shape[1] + 1),
                 bounds=(p - 1, p))"
        ]
    );
    assert_eq!(fixed("pinball-linprog", source), source);
}

#[test]
fn pipeline_fit_uses_the_last_step_in_the_same_block() {
    let source = "
from sklearn.pipeline import make_pipeline, Pipeline as P
from sklearn.linear_model import LogisticRegression as LR
pipe = make_pipeline(StandardScaler(), LR())
pipe.fit(X, y, sample_weight=w)
P(steps=[('model', LR())]).fit(X=X, y=y, weight=w)
pipe.fit(X, y, logisticregression__sample_weight=w)
if enabled:
    pipe.fit(X, y, sample_weight=w)
";
    let rule = "pipeline-fit-params";
    assert_eq!(
        marked(rule, source),
        [
            "pipe.fit(X, y, sample_weight=w)",
            "P(steps=[('model', LR())]).fit(X=X, y=y, weight=w)"
        ]
    );
    let output = fixed(rule, source);
    assert!(output.contains("pipe.fit(X, y, logisticregression__sample_weight=w)\nP("));
    assert!(output.contains("y=y, model__weight=w)"));
    assert_eq!(marked(rule, &output), [""; 0]);
    assert_eq!(
        marked(
            rule,
            &format!("{source}\nset_config(enable_metadata_routing=flag)")
        ),
        [""; 0]
    );
}

#[test]
fn pipeline_steps_preserve_call_and_step_spans() {
    let rule = "pipeline-step-form";
    let source = "
from sklearn.pipeline import Pipeline, make_pipeline as build, make_union
from sklearn.compose import ColumnTransformer
pipe = Pipeline([('smote', SMOTE()), ('model', LogisticRegression())])
build([A(), B(),],)
make_union([C()])
Pipeline(steps=[('bad__name', A())])
ColumnTransformer(transformers=[('a__b', A(), cols)])
Pipeline([A(), B()])
build(A(), SMOTE())
";
    assert_eq!(
        marked(rule, source),
        [
            "SMOTE()",
            "build([A(), B(),],)",
            "make_union([C()])",
            "'bad__name'",
            "'a__b'",
            "Pipeline([A(), B()])"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("build([A(), B(),],)", "build(A(), B(),)")
            .replace("make_union([C()])", "make_union(C())")
    );
    let other = "
import sklearn
from imblearn.pipeline import Pipeline
pipe = Pipeline([('smote', SMOTE()), ('model', LogisticRegression())])
";
    assert_eq!(marked(rule, other), [""; 0]);
}

#[test]
fn reuse_only_an_immediately_saved_probability_matrix() {
    let rule = "predict-and-predict-proba";
    let source = "
from sklearn.ensemble import RandomForestClassifier, BaggingClassifier as Bag
forest = RandomForestClassifier(random_state=0).fit(X_train, y_train)
y_pred = forest.predict(X_test)
y_score = forest.predict_proba(X_test)[:, 1]
bag = Bag()
proba = bag.predict_proba(X)
labels = bag.predict(X)
other = bag.predict(Y)
_ = bag.predict_proba(Z)
more = bag.predict(Z)
def shadowed(forest):
    p = forest.predict_proba(X)
    labels = forest.predict(X)
";
    assert_eq!(
        marked(rule, source),
        ["forest.predict(X_test)", "bag.predict(X)", "bag.predict(Z)"]
    );
    assert_eq!(
        fixed(rule, source),
        source.replace("bag.predict(X)", "bag.classes_[proba.argmax(axis=1)]")
    );
    let after = "
from sklearn.ensemble import RandomForestClassifier
forest = RandomForestClassifier(random_state=0).fit(X_train, y_train)
proba = forest.predict_proba(X_test)
y_pred = forest.classes_[proba.argmax(axis=1)]
y_score = proba[:, 1]
";
    assert_eq!(marked(rule, after), [""; 0]);
}

#[test]
fn single_row_predictions_batch_only_simple_comprehensions() {
    let rule = "predict-per-row";
    let source = "
import sklearn
import numpy as np
labels = [model.predict([row])[0] for row in X_test]
labels = model.predict(X_test)
filtered = [m.predict([r])[0] for r in X if keep(r)]
scores = (m.predict_log_proba(np.array([r])) for r in X)
for i, row in enumerate(X):
    m.predict(row.to_frame().T)
    m.predict(row.values.reshape(1, -1))
    m.predict(np.array(row).reshape(1, -1))
    m.predict(X.iloc[[i]])
    m.predict(X.iloc[i].to_numpy().reshape(1, -1))
    m.predict(X[i:i + 1])
    m.predict(X.iloc[i:i + 1])
    m.predict(X[i:i + 2])
    recursive[i+1] = m.predict([recursive[i]])
";
    assert_eq!(
        marked(rule, source),
        [
            "[model.predict([row])[0] for row in X_test]",
            "m.predict([r])",
            "m.predict_log_proba(np.array([r]))",
            "m.predict(row.to_frame().T)",
            "m.predict(row.values.reshape(1, -1))",
            "m.predict(np.array(row).reshape(1, -1))",
            "m.predict(X.iloc[[i]])",
            "m.predict(X.iloc[i].to_numpy().reshape(1, -1))",
            "m.predict(X[i:i + 1])",
            "m.predict(X.iloc[i:i + 1])",
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source.replace(
            "[model.predict([row])[0] for row in X_test]",
            "model.predict(X_test).tolist()"
        )
    );
}

#[test]
fn prefit_cross_validation_wraps_single_use_features() {
    let rule = "prefit-before-cross-validation";
    let source = "from sklearn.model_selection import cross_val_score
scaled = StandardScaler().fit_transform(X)
scores = cross_val_score(model, scaled, y)
";
    assert_eq!(
        marked(rule, source),
        ["scaled = StandardScaler().fit_transform(X)"]
    );
    let output = fixed(rule, source);
    assert!(output.contains("from sklearn.pipeline import make_pipeline"));
    assert!(
        output
            .ends_with("scores = cross_val_score(make_pipeline(StandardScaler(), model), X, y)\n")
    );
    assert_eq!(marked(rule, &output), [""; 0]);
}

#[test]
fn prefit_search_and_keyword_features() {
    let source = "
from sklearn.model_selection import cross_validate as cv, GridSearchCV as Grid
scaled = scaler.fit_transform(X)
cv(estimator=m, X=scaled, y=y)
first = scaler.fit_transform(A)
Grid(m, params).fit(first, y)
second = scaler.fit_transform(B)
search = Grid(m, params)
search.fit(second, y)
target_test = scaler.fit_transform(Y)
cv(m, target_test)
skip = pipe.fit_transform(X)
cv(m, skip)
";
    assert_eq!(
        marked("prefit-before-cross-validation", source),
        [
            "scaled = scaler.fit_transform(X)",
            "first = scaler.fit_transform(A)",
            "second = scaler.fit_transform(B)"
        ]
    );
}

#[test]
fn fold_shuffle_fixes_only_omitted_keywords_without_trivia() {
    let rule = "random-state-without-shuffle";
    let source = r"
from sklearn.model_selection import GroupKFold, KFold, StratifiedGroupKFold as SG
folds = KFold(n_splits=5, random_state=42)
SG(3, random_state=0,)
GroupKFold(3, shuffle=False, random_state=42)
KFold(3,  # keep
      random_state=42)
GroupKFold(3, \
    random_state=42)
KFold(*args, random_state=42)
KFold(random_state=42, **options)
KFold(random_state=None)
KFold(shuffle=flag, random_state=42)
def other(KFold):
    return KFold(random_state=0)
";
    let output = fixed(rule, source);
    assert!(output.contains("KFold(n_splits=5, random_state=42, shuffle=True)"));
    assert!(output.contains("SG(3, random_state=0, shuffle=True)"));
    assert_eq!(
        marked(rule, &output),
        [
            "GroupKFold(3, shuffle=False, random_state=42)",
            "KFold(3,  # keep\n      random_state=42)",
            "GroupKFold(3, \\\n    random_state=42)"
        ]
    );
}

#[test]
fn old_cross_validation_requires_explicit_split_count() {
    let source = "
from sklearn import cross_validation as old
from sklearn.model_selection import KFold
old.KFold(len(y), random_state=1)
KFold(5, random_state=1)
KFold(n_splits=5, random_state=1)
";
    assert_eq!(
        marked("random-state-without-shuffle", source),
        ["KFold(n_splits=5, random_state=1)"]
    );
}

#[test]
fn warm_start_for_separate_and_chained_fits() {
    let rule = "refit-per-n-estimators";
    let source = "
from sklearn.ensemble import RandomForestClassifier, IsolationForest as Forest
for n in [10, 50, 100]:
    forest = RandomForestClassifier(n_estimators=n, random_state=0)
    forest.fit(X_train, y_train)
    scores.append(forest.score(X_test, y_test))
def anomalies(X):
    for size in (1, 2):
        model = Forest(random_state=0, n_estimators=size).fit(X)
";
    let output = fixed(rule, source);
    assert_eq!(
        output,
        "
from sklearn.ensemble import RandomForestClassifier, IsolationForest as Forest
forest = RandomForestClassifier(warm_start=True, random_state=0)
for n in [10, 50, 100]:
    forest.set_params(n_estimators=n)
    forest.fit(X_train, y_train)
    scores.append(forest.score(X_test, y_test))
def anomalies(X):
    model = Forest(random_state=0, warm_start=True)
    for size in (1, 2):
        model.set_params(n_estimators=size).fit(X)
"
    );
    assert_eq!(marked(rule, &output), [""; 0]);
}

#[test]
fn warm_start_excludes_timing_cloning_and_nested_sweeps() {
    let rule = "refit-per-n-estimators";
    let source = "
from sklearn.ensemble import ExtraTreesRegressor as Trees
from sklearn.base import clone as duplicate
for n in [2, 4]:
    model = Trees(n_estimators=n).fit(X, y)
    duplicate(model)
for n in [2, 4]:
    model = Trees(n_estimators=n).fit(X, y)
    elapsed = timer.monotonic()
for n in [2, 4]:
    for d in [1, 2]:
        model = Trees(n_estimators=n, max_depth=d).fit(X, y)
for n in [4, 2]:
    smaller = Trees(n_estimators=n).fit(X, y)
";
    assert_eq!(
        marked(rule, source),
        ["smaller = Trees(n_estimators=n).fit(X, y)"]
    );
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn audit2_sklearn_regressions() {
    // Lambda shadowing `np` must withhold `C=np.inf` fix; store target `self.probA_ = ...` must not fire.
    let dep = "
from sklearn.linear_model import LogisticRegression
f = lambda np: LogisticRegression(penalty=None)
self.probA_ = 1
";
    assert_eq!(marked("deprecated-in-sklearn", dep), ["penalty=None"]);
    assert_eq!(fixed("deprecated-in-sklearn", dep), dep);

    // Module-level `np.random.seed(0)` must suppress `missing-random-state` even when a function shadows `np`.
    let seeded = "
import numpy as np
from sklearn.ensemble import RandomForestClassifier
np.random.seed(0)
def f(np):
    return RandomForestClassifier()
";
    assert_eq!(marked("missing-random-state", seeded), [""; 0]);

    // Assignment `X[:, j] = obj.shuffle(X[:, j])` must fire only once.
    let imp = "
from sklearn.base import clone
for j in range(X.shape[1]):
    X[:, j] = rng.shuffle(X[:, j])
    model.score(X, y)
";
    assert_eq!(marked("manual-importance-loop", imp).len(), 1);

    // `groups=None` must not fire `groups-ignored`; KFold with extra positional args withholds rename.
    let grp = "
from sklearn.model_selection import cross_val_score, KFold
cross_val_score(clf, X, y, cv=5, groups=None)
KFold().split(X, y, None)
cross_val_score(clf, X, y, cv=KFold(5, True, 42), groups=g)
";
    assert_eq!(
        marked("groups-ignored", grp),
        ["cross_val_score(clf, X, y, cv=KFold(5, True, 42), groups=g)"]
    );
    assert_eq!(fixed("groups-ignored", grp), grp);

    // `make_scorer(..., **kw)` must not fire `auc-from-labels`.
    let scorer = "
from sklearn.metrics import make_scorer, roc_auc_score
s = make_scorer(roc_auc_score, **kw)
";
    assert_eq!(marked("auc-from-labels", scorer), [""; 0]);

    // Semicolon + trailing comment on stmt must withhold `fit-before-split` deletion fix.
    let semi = "
from sklearn.model_selection import train_test_split
chosen = sel.fit_transform(X, y);  # note
X_tr, X_te, y_tr, y_te = train_test_split(chosen, y)
";
    assert_eq!(marked("fit-before-split", semi).len(), 1);
    assert_eq!(fixed("fit-before-split", semi), semi);
}

const REMOVED: &str = "removed-in-sklearn";

#[test]
fn removed_example_preserves_the_manual_splitter_migration() {
    let source = r#"from sklearn.preprocessing import OneHotEncoder
from sklearn.ensemble import RandomForestClassifier
from sklearn.model_selection import StratifiedKFold
from sklearn.cross_validation import train_test_split

encoder = OneHotEncoder(sparse=False)
names = vectorizer.get_feature_names()
forest = RandomForestClassifier(max_features="auto", random_state=0)
folds = StratifiedKFold(y, n_folds=5)"#;
    assert_eq!(
        marked(REMOVED, source),
        [
            "sklearn.cross_validation",
            "sparse",
            "vectorizer.get_feature_names()",
            r#"max_features="auto""#,
            "StratifiedKFold(y, n_folds=5)"
        ]
    );
    let output = fixed(REMOVED, source);
    assert!(output.ends_with(
        r#"from sklearn.model_selection import train_test_split

encoder = OneHotEncoder(sparse_output=False)
names = vectorizer.get_feature_names_out()
forest = RandomForestClassifier(max_features="sqrt", random_state=0)
folds = StratifiedKFold(y, n_folds=5)"#
    ));
    let after = output.replace(
        "StratifiedKFold(y, n_folds=5)",
        "StratifiedKFold(n_splits=5).split(X, y)",
    );
    assert_eq!(marked(REMOVED, &after), [""; 0]);
}

#[test]
fn removed_imports_distinguish_public_exports_and_unknown_paths() {
    let source = "from sklearn.linear_model.logistic import LogisticRegression as LR
from sklearn.neighbors.base import VALID_METRICS
from sklearn.utils.testing import all_estimators
from sklearn.datasets.imaginary import make_blobs
from sklearn.datasets.base import Bunch
import sklearn.ensemble.forest as forest
from sklearn.ensemble.forest import _helper
from sklearn.metrics.scorer import SCORERS
from sklearn.metrics.pairwise import cosine_similarity
from sklearn.feature_extraction.stop_words import ENGLISH_STOP_WORDS
from sklearn.externals.joblib import (Parallel, delayed as delay)
from sklearn.externals.joblib import missing
from sklearn.externals import joblib as jl
from .sklearn.grid_search import GridSearchCV
";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(REMOVED));
    let (safe, applied) = xpx::diagnostic::apply_fixes(source, &result.diagnostics, false);
    assert_eq!(applied, 3);
    assert!(safe.contains("from sklearn.linear_model import LogisticRegression as LR"));
    assert!(safe.contains("from sklearn.feature_extraction.text import ENGLISH_STOP_WORDS"));
    assert!(safe.contains("from joblib import (Parallel, delayed as delay)"));
    let output = fixed(REMOVED, &safe);
    for expected in [
        "from sklearn.neighbors import VALID_METRICS",
        "from sklearn.utils import all_estimators",
        "from sklearn.datasets import make_blobs",
        "from joblib import missing",
    ] {
        assert!(output.contains(expected), "{output}");
    }
    assert_eq!(
        marked(REMOVED, &output),
        [
            "sklearn.datasets.base",
            "sklearn.ensemble.forest",
            "sklearn.ensemble.forest",
            "from sklearn.externals import joblib as jl",
        ]
    );
}

#[test]
fn removed_import_moves_and_qualified_calls_keep_local_bindings() {
    let source = "import sklearn.learning_curve as lc
from sklearn import grid_search
from sklearn.preprocessing import Imputer as Missing, StandardScaler
from sklearn import preprocessing as prep, datasets as data
prep.Imputer()
data.load_boston()
import sklearn.externals.six.moves
";
    let output = fixed(REMOVED, source);
    for expected in [
        "import sklearn.model_selection as lc",
        "from sklearn import model_selection as grid_search",
        "from sklearn.impute import SimpleImputer as Missing",
        "from sklearn.preprocessing import StandardScaler",
        "from sklearn.impute import SimpleImputer",
        "SimpleImputer()",
    ] {
        assert!(output.contains(expected), "{output}");
    }
    assert_eq!(
        marked(REMOVED, &output),
        ["data.load_boston()", "import sklearn.externals.six.moves"]
    );
}

#[test]
fn removed_unsafe_drops_and_keyword_conflicts() {
    let source = "from sklearn.cluster import MiniBatchKMeans, KMeans
from sklearn.ensemble import IsolationForest, AdaBoostClassifier
from sklearn.model_selection import RandomizedSearchCV
from sklearn.linear_model import Lars, Ridge, LogisticRegression, SGDClassifier, LassoCV
MiniBatchKMeans(n_jobs=4)
KMeans(n_jobs=compute())
IsolationForest(behaviour='old')
AdaBoostClassifier(algorithm='SAMME.R')
RandomizedSearchCV(model, params, iid=True)
Lars(normalize=False)
Ridge(normalize=False)
LogisticRegression(multi_class='auto')
LogisticRegression(multi_class=mode)
SGDClassifier(n_iter=10, tol=0.1)
SGDClassifier(n_iter=12)
LassoCV(n_alphas=3, alphas=[1, 2])
";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(REMOVED));
    let (safe, applied) = xpx::diagnostic::apply_fixes(source, &result.diagnostics, false);
    assert_eq!(applied, 3);
    assert!(safe.contains("Ridge()\nLogisticRegression()"));
    assert!(safe.contains("SGDClassifier(max_iter=12, tol=None)"));
    assert!(fixed(REMOVED, source).ends_with(
        "MiniBatchKMeans()
KMeans()
IsolationForest()
AdaBoostClassifier()
RandomizedSearchCV(model, params)
Lars()
Ridge()
LogisticRegression()
LogisticRegression()
SGDClassifier(max_iter=10, tol=0.1)
SGDClassifier(max_iter=12, tol=None)
LassoCV(alphas=[1, 2])
"
    ));
}

#[test]
fn removed_wrappers_preserve_model_expressions_and_skip_conflicting_names() {
    for (setup, before, import, after) in [
        (
            "from sklearn.linear_model import LogisticRegression as LR",
            "LR(C=2, multi_class='ovr')",
            "from sklearn.multiclass import OneVsRestClassifier",
            "OneVsRestClassifier(LR(C=2))",
        ),
        (
            "from sklearn.calibration import CalibratedClassifierCV as CV",
            "CV(model, cv='prefit')",
            "from sklearn.frozen import FrozenEstimator",
            "CV(FrozenEstimator(model))",
        ),
        (
            "from sklearn.calibration import CalibratedClassifierCV as CV",
            "CV(cv='prefit', estimator=get_model(), method='sigmoid')",
            "from sklearn.frozen import FrozenEstimator",
            "CV(estimator=FrozenEstimator(get_model()), method='sigmoid')",
        ),
        (
            "from sklearn.linear_model import LogisticRegression as LR",
            "LR(penalty='none')",
            "import numpy as np",
            "LR(C=np.inf)",
        ),
    ] {
        let source = format!("{setup}\n{before}\n");
        assert_eq!(
            fixed(REMOVED, &source),
            format!("{setup}\n{import}\n{after}\n")
        );
    }
    let source = "from sklearn.calibration import CalibratedClassifierCV as CV
from sklearn.linear_model import LogisticRegression as LR
def run(FrozenEstimator, OneVsRestClassifier, np):
    CV(model, cv='prefit')
    LR(multi_class='ovr')
    LR(penalty='none')
CV(*args, cv='prefit')
CV(model,
   cv='prefit')
LR(penalty='none', C=1)
LR(penalty='none', **options)
";
    assert_eq!(marked(REMOVED, source).len(), 7);
    assert_eq!(fixed(REMOVED, source), source);
}

#[test]
fn removed_guards_rebinding_splats_and_grid_values() {
    let source = "import sklearn
from sklearn.preprocessing import OneHotEncoder as Encoder
from sklearn.model_selection import LeaveOneOut, GroupKFold, cross_validate
class Local:
    def get_feature_names(self): pass
vec.get_feature_names()
def custom(Encoder):
    Encoder(sparse=True)
try:
    from sklearn.grid_search import GridSearchCV
    Encoder(sparse=False)
except (ImportError, TypeError):
    pass
if sklearn.__version__ < '1.2':
    Encoder(sparse=True)
Encoder(sparse=True, sparse_output=False)
Encoder(sparse=True)
GroupKFold(n_folds=5)
LeaveOneOut(y)
cross_validate(model, X, y, *other)
cross_validate(model, X, y, 4)
params = {'pipe__rf__max_features': ['auto', 1], 'solver': ['auto']}
";
    assert_eq!(
        marked(REMOVED, source),
        [
            "sparse",
            "n_folds",
            "LeaveOneOut(y)",
            "cross_validate(model, X, y, 4)",
            "'auto'"
        ]
    );
}

#[test]
fn removed_version_dependent_and_multiline_fixes() {
    let source = "from sklearn.linear_model import LogisticRegression, LassoCV, SGDRegressor
from sklearn.preprocessing import OneHotEncoder
OneHotEncoder(sparse=False)
LassoCV(alphas=None, n_alphas=5)
LassoCV(
    n_alphas=5, alphas=[0.1])
LogisticRegression(
    multi_class='ovr', C=1)
SGDRegressor(n_iter=5, max_iter=10)
";
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(REMOVED));
    assert_eq!(
        xpx::diagnostic::apply_fixes(source, &result.diagnostics, false).1,
        0
    );
    assert_eq!(
        marked(REMOVED, source),
        [
            "sparse",
            "LassoCV(alphas=None, n_alphas=5)",
            "n_alphas=5",
            "multi_class='ovr'",
            "n_iter=5"
        ]
    );
    assert!(fixed(REMOVED, source).ends_with(
        "OneHotEncoder(sparse_output=False)
LassoCV(alphas=5)
LassoCV(
    alphas=[0.1])
LogisticRegression(
    C=1)
SGDRegressor(n_iter=5, max_iter=10)
"
    ));
}

#[test]
fn removed_metrics_use_root_losses_and_response_methods() {
    let source = "
from sklearn.metrics import mean_squared_error, make_scorer
import sklearn.metrics as m
rmse = mean_squared_error(y_test, y_pred, squared=False)
scorer = make_scorer(roc_auc_score, needs_proba=True)
m.log_loss(y, p, eps='auto')
m.make_scorer(f, needs_threshold=False)
m.make_scorer(f, needs_threshold=True)
m.plot_det_curve
m.jaccard_similarity_score
";
    let out = fixed("removed-metric-api", source);
    assert!(out.contains(", root_mean_squared_error"));
    assert!(out.contains("rmse = root_mean_squared_error(y_test, y_pred)"));
    assert!(out.contains(r#"make_scorer(roc_auc_score, response_method="predict_proba")"#));
    assert!(out.contains("m.log_loss(y, p)\nm.make_scorer(f)\n"));
    assert!(out.contains(r#"response_method=("decision_function", "predict_proba")"#));
    assert!(out.contains("m.DetCurveDisplay.from_estimator"));
    assert_eq!(
        marked("removed-metric-api", &out),
        ["m.jaccard_similarity_score"]
    );
}

#[test]
fn removed_metrics_with_conflicts_or_dynamic_values() {
    let source = "
from sklearn.metrics import RocCurveDisplay as D
import sklearn.metrics as m
m.mean_squared_error(y, p, squared=flag)
m.mean_squared_error(y, p, squared=False, **opts)
m.make_scorer(f, needs_proba=flag)
m.make_scorer(f, needs_threshold=True, response_method=mode)
D(name='a', estimator_name='b')
D.from_predictions(y, y_pred=p, y_score=q)
D.from_estimator(model, X, y, color=c, **opts)
def other(m):
    m.log_loss(y, p, eps=0)
";
    assert_eq!(marked("removed-metric-api", source).len(), 7);
    assert_eq!(fixed("removed-metric-api", source), source);
}

#[test]
fn removed_roc_display_handles_extra_keywords() {
    let source = "
from sklearn.metrics import RocCurveDisplay as D
D(estimator_name=n, **opts)
D.from_predictions(y, y_pred=p, **opts)
D.from_cv_results(cv_results=res, color=c, ax=ax, lw=2)
D.from_estimator(model, X, y, color=c, chance_level_kwargs=opts)
";
    let out = fixed("removed-metric-api", source);
    assert!(out.contains("D(name=n, **opts)"));
    assert!(out.contains("D.from_predictions(y, y_score=p, **opts)"));
    assert!(out.contains(r#"cv_results=res, ax=ax, curve_kwargs={"color": c, "lw": 2}"#));
    assert!(out.contains(r#"chance_level_kwargs=opts, curve_kwargs={"color": c}"#));
}

#[test]
fn scaled_targets_wrap_single_use_fit_and_respect_module_inverses() {
    let source = "
import numpy as np
from sklearn.linear_model import Ridge
log_target = np.log1p(y)
regressor = model.fit(X, log_target)
z = scaler.fit_transform(label_val.reshape(-1, 1))
fitted = Ridge().fit(X, z)
other = scaler.fit_transform(labels)
";
    let rule = "scaled-target-without-inverse";
    let out = fixed(rule, source);
    assert!(out.contains("regressor = TransformedTargetRegressor(regressor=model, func=np.log1p, inverse_func=np.expm1).fit(X, y)"));
    assert!(out.contains(
        "TransformedTargetRegressor(regressor=Ridge(), transformer=scaler).fit(X, label_val)"
    ));
    assert_eq!(
        marked(rule, &format!("{source}restore.inverse_transform(z)")),
        [""; 0]
    );
}

#[test]
fn scalers_move_after_splitting_the_matching_input() {
    let source = "
from sklearn.model_selection import train_test_split as split
from sklearn.preprocessing import StandardScaler
scaled = StandardScaler().fit_transform(X)
X_train, X_test = split(scaled)
imputer.fit(X)
train, test = split(X, random_state=1)
scaler.fit(X)
other_train, other_test = split(other)
";
    let rule = "scaler-fit-before-split";
    assert_eq!(
        marked(rule, source),
        ["StandardScaler().fit_transform(X)", "imputer.fit(X)"]
    );
    let out = fixed(rule, source);
    assert!(out.contains("X_train, X_test = split(X)\nscaler = StandardScaler().fit(X_train)"));
    assert!(out.contains("X_test = scaler.transform(X_test)"));
    assert!(out.contains("split(X, random_state=1)\nimputer.fit(train)"));
}

#[test]
fn score_reuses_predictions_for_known_estimator_families() {
    let source = "
from sklearn.ensemble import RandomForestClassifier as Forest
from sklearn.svm import NuSVR
from sklearn.metrics import f1_score
forest = Forest(random_state=0).fit(X_train, y_train)
y_pred = forest.predict(X_test)
accuracy = forest.score(X_test, y_test)
f1 = f1_score(y_test, forest.predict(X_test))
reg = NuSVR()
p = reg.fit(X, y).predict(Z)
s = reg.score(Z, actual)
s2 = reg.score(other, actual)
";
    let out = fixed("score-after-predict", source);
    // Both metrics extend the same import. The second edit applies on the next pass.
    let out = fixed("score-after-predict", &out);
    assert!(out.contains("accuracy = accuracy_score(y_test, y_pred)"));
    assert!(out.contains("f1 = f1_score(y_test, y_pred)"));
    assert!(out.contains("s = r2_score(actual, p)"));
    assert!(out.contains("s2 = reg.score(other, actual)"));
}

#[test]
fn score_reuse_stops_at_refits_and_other_statements() {
    let prefix = "from sklearn.ensemble import RandomForestClassifier\nfrom sklearn.metrics import f1_score\nm = RandomForestClassifier().fit(train, labels)\np = m.predict(X)\n";
    let rule = "score-after-predict";
    for barrier in [
        "m.fit(X, other_y)",
        "alias.fit(X, other_y)",
        "fitted = m.fit(X, other_y)",
        "z = m.fit(X, other_y).score(X, y)",
        "z = wrap(alias.partial_fit(X, other_y))",
        "z = alias.set_params(n_estimators=2)",
        "if condition:\n    m.fit(X, other_y)",
        "print('intervening statement')",
    ] {
        let source =
            format!("{prefix}{barrier}\na = m.score(X, y)\nf = f1_score(y, m.predict(X))\n");
        assert_eq!(marked(rule, &source), [""; 0], "{barrier}");
        assert_eq!(fixed(rule, &source), source, "{barrier}");
        let fresh = format!(
            "{prefix}{barrier}\np2 = m.predict(X)\na = m.score(X, y)\nf = f1_score(y, m.predict(X))\n"
        );
        assert_eq!(
            marked(rule, &fresh),
            ["m.score(X, y)", "f1_score(y, m.predict(X))"],
            "{barrier}"
        );
        let out = fixed(rule, &fresh);
        assert!(out.contains("accuracy_score(y, p2)"), "{barrier}: {out}");
        assert!(out.contains("f1_score(y, p2)"), "{barrier}: {out}");
    }
}

#[test]
fn ambiguous_estimator_scores_have_no_automatic_metric() {
    let source = "
from sklearn.svm import SVC, SVR
from sklearn.tree import DecisionTreeClassifier
if classify:
    model = SVC()
    other = SVC()
else:
    model = SVR()
    other = DecisionTreeClassifier()
p = model.predict(X)
q = other.predict(X)
model.score(X,y)
other.score(X,y)
";
    assert_eq!(marked("score-after-predict", source), ["model.score(X,y)"]);
    assert_eq!(fixed("score-after-predict", source), source);
}

#[test]
fn training_scores_suppress_held_out_and_sibling_evaluations() {
    let source = "
import sklearn.metrics as metrics
model.fit(X_train, y_train)
print(model.score(X_train, y_train))
metrics.roc_auc_score(y_train, model.predict_proba(X_train)[:, 1])
metrics.accuracy_score(y_train, saved)
";
    let rule = "score-on-training-rows";
    assert_eq!(
        marked(rule, source),
        [
            "model.score(X_train, y_train)",
            "metrics.roc_auc_score(y_train, model.predict_proba(X_train)[:, 1])"
        ]
    );
    for other in [
        "model.score(train_validation, y)",
        "model.score(X_test, y_test)",
        "def evaluate():\n    model.predict(X_te)",
        "from sklearn.model_selection import cross_validate as cv\ncv(model,X,y)",
    ] {
        assert_eq!(marked(rule, &format!("{source}{other}")), [""; 0]);
    }
}

#[test]
fn function_transformer_only_replaces_complete_scaling_lambdas() {
    let source = "
import numpy as np
from sklearn.preprocessing import FunctionTransformer as FT
pipe = make_pipeline(FT(lambda X: (X - X.mean(axis=0)) / X.std(axis=0)), model)
a = FT(func=lambda x: (x - np.min(x, axis=0)) / (np.max(x, axis=0) - np.min(x, axis=0)))
b = FT(lambda X: X / np.nanmax(X))
c = FT(lambda X: X / X.std(axis=-1))
d = FT(lambda X: X / X.mean(axis=1))
e = FT(lambda X: (X - X.mean()) / X.std(), validate=True)
";
    let rule = "stateful-function-transformer";
    let out = fixed(rule, &fixed(rule, source));
    assert!(out.contains("make_pipeline(StandardScaler(), model)"));
    assert!(out.contains("a = MinMaxScaler()"));
    assert_eq!(
        marked(rule, &out),
        [
            "FT(lambda X: X / np.nanmax(X))",
            "FT(lambda X: (X - X.mean()) / X.std(), validate=True)"
        ]
    );
}

#[test]
fn transformed_target_requires_either_a_pair_or_transformer() {
    let source = "
import numpy as np
from sklearn.compose import TransformedTargetRegressor as T
model = T(regressor=Ridge(), func=np.log1p)
T(func=np.log, inverse_func=np.exp, transformer=scaler)
T(transformer=scaler, func=np.log, inverse_func=np.exp)
T(func=op)
T(inverse_func=inv)
T(func=None)
T(func=op, **opts)
T(transformer=None, func=np.log, inverse_func=np.exp)
def shadowed(T):
    T(func=np.log1p)
";
    let rule = "transformed-target-pair";
    let out = fixed(rule, source);
    assert!(out.contains("model = T(regressor=Ridge(), func=np.log1p, inverse_func=np.expm1)"));
    assert_eq!(out.matches("T(transformer=scaler)").count(), 2);
    assert_eq!(marked(rule, &out), ["T(func=op)", "T(inverse_func=inv)"]);
}

#[test]
fn tsne_exact_only_removes_the_literal_method_on_sklearn() {
    let source = r#"
from sklearn.manifold import TSNE as Embed
embedding = Embed(method="exact", random_state=0).fit_transform(X)
Embed(method=choice)
Embed(method='barnes_hut')
def other(Embed):
    return Embed(method="exact")
"#;
    let rule = "tsne-exact";
    assert_eq!(
        marked(rule, source),
        [r#"Embed(method="exact", random_state=0)"#]
    );
    assert!(fixed(rule, source).contains("embedding = Embed(random_state=0).fit_transform(X)"));
}

#[test]
fn scoring_names_preserve_quotes_and_leave_templates_and_custom_names_alone() {
    let source = r#"
from sklearn.model_selection import cross_val_score, cross_validate
from sklearn.metrics import get_scorer
from skopt import BayesSearchCV
scores = cross_val_score(model, X, y, scoring="mean_squared_error")
cross_validate(model, X, scoring=('f1_score', 'brier_score_loss', 'auc', 'neg_log_loss'))
cross_validate(model, X, scoring=[r'bad', f'{name}', 'x%s', '{name}', 'roc_auc_ovr_weighted'])
get_scorer('accuracy_score')
BayesSearchCV(model, params, scoring='root_mean_squared_log_error')
def other(cross_validate):
    cross_validate(model, X, scoring='unknown')
"#;
    let rule = "unknown-scoring-name";
    let out = fixed(rule, source);
    assert!(
        out.contains(r#"scores = cross_val_score(model, X, y, scoring="neg_mean_squared_error")"#)
    );
    assert!(out.contains("('f1', 'neg_brier_score', 'auc', 'neg_log_loss')"));
    assert!(out.contains("get_scorer('accuracy')"));
    assert!(out.contains("scoring='neg_root_mean_squared_log_error'"));
    assert_eq!(marked(rule, &out), ["'auc'"]);
}

#[test]
fn vectorizers_merge_chains_but_only_flag_separate_calls() {
    let source = "
from sklearn.feature_extraction.text import TfidfVectorizer as V, CountVectorizer
vectorizer = V()
X = vectorizer.fit(docs).transform(docs)
counts = (CountVectorizer().fit(docs)).transform(docs)
vectorizer.fit(docs)
Y = vectorizer.transform(docs)
Z = vectorizer.fit(docs).transform(test)
def other(vectorizer):
    return vectorizer.fit(docs).transform(docs)
";
    let rule = "vectorizer-fit-then-transform";
    let out = fixed(rule, source);
    assert!(out.contains("X = vectorizer.fit_transform(docs)"));
    assert!(out.contains("counts = (CountVectorizer()).fit_transform(docs)"));
    assert!(out.contains("Z = vectorizer.fit(docs).transform(test)"));
    assert_eq!(marked(rule, &out), ["vectorizer.fit(docs)"]);
}

#[test]
fn audit8c_sklearn_regressions() {
    // 1. Multiline parenthesized alias in Imputer import split stays valid Python.
    let multiline_import = "\
from sklearn.preprocessing import (
    Imputer,
    StandardScaler as
    SS,
)
";
    let out = fixed("removed-in-sklearn", multiline_import);
    assert!(out.contains("from sklearn.impute import SimpleImputer as Imputer"));
    assert!(out.contains("from sklearn.preprocessing import StandardScaler as SS"));
    assert!(ruff_python_parser::parse_module(&out).is_ok());

    // 2. Trailing semicolon on scaled target assignment withholds unsafe deletion.
    let semi = "\
import numpy as np
from sklearn.linear_model import Ridge
y_log = np.log1p(y);
Ridge().fit(X, y_log)
";
    assert_eq!(
        marked("scaled-target-without-inverse", semi),
        ["y_log = np.log1p(y)"]
    );
    assert_eq!(fixed("scaled-target-without-inverse", semi), semi);

    // 3. Conditional / late imports in eager scope do not emit NameError fixes.
    let conditional = "\
from typing import TYPE_CHECKING
from sklearn.linear_model import LogisticRegression
if TYPE_CHECKING:
    import numpy as np
model = LogisticRegression(penalty=None)
";
    let cond_out = fixed("removed-in-sklearn", conditional);
    assert_eq!(cond_out, conditional);

    let late_from = "\
import sklearn.preprocessing
imp = sklearn.preprocessing.Imputer()
from sklearn.impute import KNNImputer
";
    let late_out = fixed("removed-in-sklearn", late_from);
    assert_eq!(late_out, late_from);
}

#[test]
fn scorer_direction_respects_aliases_and_explicit_choices() {
    let src = "
from sklearn.metrics import make_scorer as score, mean_absolute_error as mae
score(mae,)
score(score_func=custom.asymmetric_loss)
score(mase, greater_is_better=True)
score(log_loss, **options)
score(*args)
score(accuracy_score)
def shadow(score):
    score(mae)
";
    let rule = "make-scorer-loss-direction";
    assert_eq!(
        marked(rule, src),
        ["score(mae,)", "score(score_func=custom.asymmetric_loss)"]
    );
    assert_eq!(marked(rule, &fixed(rule, src)), [""; 0]);
}

#[test]
fn prefit_threshold_sets_or_replaces_refit_only_on_resolved_calls() {
    let src = "
from sklearn.model_selection import TunedThresholdClassifierCV as Tune
Tune(clf, cv='prefit', refit=True)
Tune(clf, cv='prefit', **options)
Tune(clf, cv='prefit', refit=False)
def custom():
    Tune = factory
    Tune(clf, cv='prefit')
";
    let rule = "tuned-threshold-prefit-refit";
    assert_eq!(fixed(rule, src), src.replace("refit=True", "refit=False"));
    assert_eq!(marked(rule, src).len(), 1);
}

#[test]
fn pipeline_scaling_matches_resolved_steps_and_preserves_grouping() {
    let src = "
from sklearn.pipeline import Pipeline as P, make_pipeline as build
from sklearn.svm import SVC as Model
from sklearn.preprocessing import RobustScaler as Scale
build((Model()))
P(steps=[('model', Model())])
build(Scale(), Model())
scaled = Scale()
build(scaled, Model())
P([('prep', scaled), ('model', Model())])
P([('scaler', transform), ('model', Model())])
build(*steps, Model())
def shadow(Model):
    build(Model())
def conflict(StandardScaler):
    build(Model())
";
    let rule = "unscaled-pipeline-estimator";
    assert_eq!(
        marked(rule, src),
        ["Model()", "('model', Model())", "Model()"]
    );
    let output = fixed(rule, src);
    assert!(output.contains("build(StandardScaler(), (Model()))"));
    assert!(output.contains(r#"P(steps=[("scaler", StandardScaler()), ('model', Model())])"#));
    assert_eq!(marked(rule, &output), ["Model()"]);
}

#[test]
fn named_pipeline_steps_do_not_insert_quotes_in_f_strings() {
    let src = r#"from sklearn.pipeline import Pipeline
from sklearn.svm import SVC
f"{Pipeline([('svc', SVC())])}"
"#;
    let rule = "unscaled-pipeline-estimator";
    assert_eq!(marked(rule, src), ["('svc', SVC())"]);
    assert_eq!(fixed(rule, src), src);
}

#[test]
fn target_encoder_cross_fit_only_direct_same_name_chains() {
    let source = r"from sklearn.preprocessing import TargetEncoder as TE
import sklearn.preprocessing as pre
TE().fit(X, y).transform(X)
TE(smooth=0).fit(X=keys, y=target).transform(X=keys)
pre.TargetEncoder().fit(X, y=y).transform(X=X)
TE().fit(X, y).transform(test)
TE().fit_transform(X, y)
enc.fit(X, y).transform(X)
TE().fit(load_X(), y).transform(load_X())
TE().fit(X[:], y).transform(X[:])
TE().fit(obj.X, y).transform(obj.X)
TE().fit(X, get_y()).transform(X)
TE(*opts).fit(X, y).transform(X)
TE(**opts).fit(X, y).transform(X)
TE().fit(*args).transform(X)
TE().fit(X, y, **opts).transform(X)
TE().fit(X, y).transform(*args)
TE().fit(X, y).transform(X, **opts)
TE().fit(X, y, extra).transform(X)
TE().fit(X, y).transform(X, extra)
TE().fit(X, other=y).transform(X)
def shadow(TE):
    TE().fit(X, y).transform(X)
def shadow_module(pre):
    pre.TargetEncoder().fit(X, y).transform(X)
";
    let rule = "target-encoder-fit-then-transform";
    assert_eq!(
        marked(rule, source),
        ["transform", "transform", "transform"]
    );
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.message.contains("fit_transform"))
    );
}

#[test]
fn target_encoder_cross_fit_ignores_other_imports_and_rebinding() {
    let rule = "target-encoder-fit-then-transform";
    for source in [
        "from category_encoders import TargetEncoder\nTargetEncoder().fit(X, y).transform(X)\n",
        "from sklearn.preprocessing import TargetEncoder as TE\nTE = other\nTE().fit(X, y).transform(X)\n",
    ] {
        assert!(marked(rule, source).is_empty(), "{source}");
    }
}

#[test]
fn dict_vectorizer_fit_then_transform_positives_and_no_fix() {
    let source = r#"from sklearn.feature_extraction import DictVectorizer, DictVectorizer as DV
import sklearn.feature_extraction as fe

def matrix(records):
    dv = DictVectorizer()
    dv.fit(records)
    print(dv.vocabulary_)
    return dv.transform(records)

def hpp3_example():
    dv = DV()
    token_dict = [{"there": 1, "is": 1}, {"a": 2, "dog": 1}]
    dv.fit(token_dict)
    print("Vocabulary:")
    print(dv.vocabulary_)
    v = dict(dv.vocabulary_)
    names = dv.get_feature_names_out()
    return v, names, dv.transform(token_dict)

def chained_and_variants(records, obj):
    a = DictVectorizer().fit(records).transform(records)
    b = (fe.DictVectorizer(sparse=False).fit(records)).transform(records)
    dv = fe.DictVectorizer()
    c = dv.fit(records).transform(records)
    dv2 = DictVectorizer()
    dv2.fit([{"a": 1}])
    d = dv2.transform([{"a": 1}])
    dv3 = DictVectorizer()
    dv3.fit(obj.records)
    obj.vocab = dv3.vocabulary_
    e = dv3.transform(obj.records)
    dv4 = DictVectorizer()
    dv4.fit(records)
    records = dv4.transform(records)
    return a, b, c, d, e, records
"#;
    let rule = "vectorizer-fit-then-transform";
    assert_eq!(
        marked(rule, source),
        [
            "dv.fit(records)",
            "dv.fit(token_dict)",
            "DictVectorizer().fit(records).transform(records)",
            "(fe.DictVectorizer(sparse=False).fit(records)).transform(records)",
            "dv.fit(records).transform(records)",
            "dv2.fit([{\"a\": 1}])",
            "dv3.fit(obj.records)",
            "dv4.fit(records)",
        ]
    );
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(result.diagnostics.iter().all(|d| {
        d.message == "DictVectorizer reads these records twice. When the records are unchanged and replayable, use fit_transform to fit and build the matrix in one pass."
    }));
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn dict_vectorizer_resolves_each_straight_line_assignment() {
    let source = r"from sklearn.feature_extraction import DictVectorizer
for batch in batches:
    dv = DictVectorizer()
    dv.fit(batch)
    x = dv.transform(batch)
    dv = DictVectorizer(sparse=False)
    dv.fit(other)
    y = dv.transform(other)
    if condition:
        dv = custom()
    else:
        dv = DictVectorizer()
    dv.fit(records)
    z = dv.transform(records)
";
    assert_eq!(
        marked("vectorizer-fit-then-transform", source),
        ["dv.fit(batch)", "dv.fit(other)"]
    );
}

#[test]
fn dict_vectorizer_does_not_cross_indirect_mutations() {
    let source = r"from sklearn.feature_extraction import DictVectorizer
from builtins import print as show

def install():
    global show
    show = swap

install()
dv = DictVectorizer()
dv.fit(records)
show(dv.vocabulary_)
x = dv.transform(records)
row = {'a': 1}
dv.fit([row])
row['a'] = 2
y = dv.transform([row])
dv.fit(clean)
print(dv.vocabulary_)
z = dv.transform(clean)
";
    assert_eq!(
        marked("vectorizer-fit-then-transform", source),
        ["dv.fit(clean)"]
    );
}

#[test]
fn dict_vectorizer_fit_then_transform_negative_controls_and_guards() {
    let rule = "vectorizer-fit-then-transform";
    let setup = "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndv.fit(records)\n";
    let transform = "\nX = dv.transform(records)\n";
    for intervening in [
        "records = other",
        "records += extra",
        "records[0] = {'a': 1}",
        "row['a'] = 2",
        "cache[records.pop()['a']] = True",
        "obj, cache[records.pop()['a']] = pair",
        "get_cache(records.pop()).flag = True",
        "cache[records.pop()['a']]: bool",
        "value: inspect(records.pop()) = 1",
        "records.append({'a': 1})",
        "for row in records:\n    row['a'] *= 2",
        "if flag:\n    records = clean(records)",
        "if (records := clean(records)):\n    pass",
        "for records in batches:\n    pass",
        "with load() as records:\n    pass",
        "dv = DictVectorizer()",
        "dv.fit(other)",
        "dv.restrict(support)",
        "dv.set_params(sparse=False)",
        "dv.sparse = False",
        "print = mutator\nprint(dv.vocabulary_)",
    ] {
        let source = format!("{setup}{intervening}{transform}");
        assert!(
            marked(rule, &source).is_empty(),
            "unexpected hit:\n{source}"
        );
    }
    for source in [
        // Different train/test datasets and effectful arguments (standalone & chained)
        "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndv.fit(train)\nX = dv.transform(test)\nY = DictVectorizer().fit(train).transform(test)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndv.fit(next(batches))\nX = dv.transform(next(batches))\nY = dv.fit(next(batches)).transform(next(batches))\n",
        // Deferred bodies (generator, lambda, comprehension, nested def)
        "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndv.fit(records)\nmats = (dv.transform(records) for _ in range(1))\nrecords = test\nX = next(mats)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndv.fit(records)\nmats = [dv.transform(records) for records in batches]\nfn = lambda records: dv.transform(records)\ndef inner():\n    return dv.transform(records)\n",
        // Subclasses overriding fit (distinct or same name)
        "from sklearn.feature_extraction import DictVectorizer\nclass CustomDV(DictVectorizer):\n    def fit(self, X, y=None):\n        return super().fit(X, y)\ndv = CustomDV()\ndv.fit(records)\nX = dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer as _DV\nclass DictVectorizer(_DV):\n    def fit(self, X, y=None):\n        return super().fit(X, y)\ndv = DictVectorizer()\ndv.fit(records)\nX = dv.transform(records)\n",
        // Shadowing, rebinding, wildcards, PEP 695, untyped params, recursive/cyclic factories
        "from sklearn.feature_extraction import DictVectorizer\ndef f(DictVectorizer, records):\n    dv = DictVectorizer()\n    dv.fit(records)\n    return dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndef f(dv, records):\n    dv.fit(records)\n    return dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer as DV\nDV = other\ndv = DV()\ndv.fit(records)\nX = dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer as DV\ndef mutate():\n    global DV\n    DV = other\ndv = DV()\ndv.fit(records)\nX = dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer\nfrom compat import *\ndv = DictVectorizer()\ndv.fit(records)\nX = dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndef f[DictVectorizer](records):\n    dv = DictVectorizer()\n    dv.fit(records)\n    return dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndef f[dv](records):\n    dv.fit(records)\n    return dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndef f():\n    return f()\ndv = f()\ndv.fit(records)\nX = dv.transform(records)\n",
        "from sklearn.feature_extraction import DictVectorizer\ndv = DictVectorizer()\ndv = dv.copy()\ndv.fit(records)\nX = dv.transform(records)\n",
    ] {
        assert!(marked(rule, source).is_empty(), "unexpected hit:\n{source}");
    }
}
