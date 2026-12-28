//! Focused `sklego` cases: the spec examples and the variants that the golden samples do not reach.

use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::{RuleSet, Severity};

fn rule_set(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("sklego/{rule}")], &[]).expect("rule must be registered")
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
fn fixed(rule: &str, source: &str) -> String {
    let path = Path::new("sample.py");
    let rules = rule_set(rule);
    let result = xpx::check_source(source, path, &rules);
    let (output, _) = apply_fixes(source, &result.diagnostics, true);
    let after = xpx::check_source(&output, path, &rules);
    assert!(after.syntax_error.is_none(), "invalid fix: {output}");
    output
}

#[test]
fn add_lags_positive() {
    let rule = "add-lags-positive";
    let source = r#"from sklego.pandas_utils import add_lags
features = add_lags(frame, "sales", [1, 2])
add_lags(x, y, lags=(0, 3))
add_lags(x, y, [-2, 1])
add_lags(x, y, tuple(range(0, 5, 2)))
add_lags(x, y, range(1))
def shadow(add_lags):
    return add_lags(x, y, 1)
"#;
    assert_eq!(
        marked(rule, source),
        [
            "[1, 2]",
            "(0, 3)",
            "add_lags(x, y, [-2, 1])",
            "add_lags(x, y, tuple(range(0, 5, 2)))"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("[1, 2]", "[-1, -2]")
            .replace("(0, 3)", "(0, -3)")
    );
}

#[test]
fn column_capper_fraction() {
    let rule = "column-capper-fraction";
    let source = "from sklego.preprocessing import ColumnCapper\ncapper = ColumnCapper(quantile_range=(0.05, 0.95))\nColumnCapper([.001, .9870,])\nColumnCapper((0, 1.0))\nColumnCapper((0.2, 95))";
    assert_eq!(
        marked(rule, source),
        ["(0.05, 0.95)", "[.001, .9870,]", "(0, 1.0)"]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("(0.05, 0.95)", "(5, 95)")
            .replace("[.001, .9870,]", "[0.1, 98.70,]")
            .replace("(0, 1.0)", "(0, 100)")
    );
}

#[test]
fn dataset_frame_and_xy() {
    let rule = "dataset-frame-and-xy";
    let source = "from sklego.datasets import load_penguins as load\nX, y = load(return_X_y=True, as_frame=True)\nload(as_frame=True, return_X_y=True)\nload(as_frame=True, return_X_y=False)";
    assert_eq!(
        fixed(rule, source),
        source
            .replace("return_X_y=True, ", "")
            .replace(", return_X_y=True", "")
    );
}

#[test]
fn debug_pipeline_default_log() {
    let rule = "debug-pipeline-default-log";
    let source = "from sklego.pipeline import DebugPipeline\npipeline = DebugPipeline(steps, log_callback=\"default\")";
    assert_eq!(marked(rule, source), ["log_callback=\"default\""]);
    assert!(fixed(rule, source).contains("log_callback=lambda output, execution_time"));
    for setup in [
        "import logging as log",
        "from logging import INFO",
        "def test_logs(caplog): pass",
    ] {
        assert_eq!(marked(rule, &format!("{source}\n{setup}")), [""; 0]);
    }
}

#[test]
fn decay_on_shuffled_rows() {
    let rule = "decay-on-shuffled-rows";
    let source = "from sklearn.model_selection import train_test_split as split
from sklego.meta import DecayEstimator as Decay
split(X, y, random_state=0)
split(X, shuffle=True, stratify=None)
split(X, stratify=y)
split(X, shuffle=flag)
split(X, shuffle=False)
split(X, **options)
model = Decay(Ridge()).fit(X_train, y_train)";
    assert_eq!(
        marked(rule, source),
        [
            "split(X, y, random_state=0)",
            "True",
            "split(X, stratify=y)",
            "split(X, shuffle=flag)"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("random_state=0", "random_state=0, shuffle=False")
            .replace("shuffle=True", "shuffle=False")
    );
    assert_eq!(
        marked(rule, source.split("model =").next().unwrap()),
        [""; 0]
    );
}

#[test]
fn decay_without_sample_weight() {
    let rule = "decay-without-sample-weight";
    let source = "from sklego.meta import DecayEstimator
from sklearn.pipeline import make_pipeline
from sklearn.neighbors import KNeighborsClassifier as KNN
model = DecayEstimator(make_pipeline(StandardScaler(), Ridge()))
DecayEstimator(model=KNN())
DecayEstimator(make_pipeline(A(), B(), C()))
DecayEstimator(make_pipeline(A(), B()), decay_kwargs={})";
    assert_eq!(marked(rule, source).len(), 4);
    assert_eq!(
        fixed(rule, source),
        source.replace(
            "DecayEstimator(make_pipeline(StandardScaler(), Ridge()))",
            "make_pipeline(StandardScaler(), DecayEstimator(Ridge()))"
        )
    );
}

#[test]
fn deprecated_in_sklego() {
    let rule = "deprecated-in-sklego";
    let source = "from sklego.model_selection import KlusterFoldValidation, TimeGapSplit
from sklego.preprocessing import ColumnCapper as C
folds = KlusterFoldValidation(cluster_method=KMeans(3))
splitter = TimeGapSplit(date_serie=dates)
capper = C().fit(X)
width = capper.n_columns_
C().fit(X).n_columns_
capper.n_columns_ = 1
del capper.n_columns_
TimeGapSplit(date_serie=x, date_series=y)
other.n_columns_";
    assert_eq!(
        marked(rule, source),
        [
            "KlusterFoldValidation",
            "KlusterFoldValidation",
            "date_serie=dates",
            "capper.n_columns_",
            "C().fit(X).n_columns_"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("Kluster", "Cluster")
            .replace("date_serie=dates", "date_series=dates")
            .replacen("n_columns_", "n_features_in_", 2)
    );
    let mlp = "from sklego.linear_model import DeadZoneRegressor\nfrom sklearn.neural_network import MLPRegressor\nmodel.coefs_";
    assert_eq!(marked(rule, mlp), [""; 0]);
}

#[test]
fn dict_mapper_not_int() {
    let rule = "dict-mapper-not-int";
    let source = r#"from sklego.preprocessing import DictMapper
mapper = DictMapper({"low": 0.5, "high": 1.7}, default=-1)
DictMapper(mapper={"a": "x"}, default=0)
DictMapper({"a": 1}, float("nan"))
DictMapper({"a": " -12 "}, default=0)
DictMapper({"a": 1.0}, default=0)
"#;
    assert_eq!(marked(rule, source).len(), 3);
    let after = fixed(rule, source);
    assert_eq!(
        after
            .matches("from sklearn.preprocessing import FunctionTransformer")
            .count(),
        1
    );
    assert!(after.contains(r#"mapping={"low": 0.5, "high": 1.7}, default=-1"#));
    assert_eq!(marked(rule, &after), [""; 0]);
}

#[test]
fn estimator_transformer_proba() {
    let rule = "estimator-transformer-proba";
    let source = r#"from sklego.meta import EstimatorTransformer
features = EstimatorTransformer(LogisticRegression(), predict_func="predict_proba")
features = EstimatorTransformer(LogisticRegression(), predict_func="decision_function")
EstimatorTransformer(model, "predict_log_proba")
EstimatorTransformer(model, other="predict_proba")
"#;
    assert_eq!(marked(rule, source).len(), 2);
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn group_time_series_split_folds() {
    let rule = "group-time-series-split-folds";
    let source = "from sklego.model_selection import GroupTimeSeriesSplit as Split\nfolds = Split(n_splits=6)\nSplit(10)\nSplit(5)\nSplit(n_splits=compute(6))\nSplit(0x10)";
    assert_eq!(marked(rule, source), ["6", "10"]);
    assert_eq!(
        fixed(rule, source),
        source
            .replace("n_splits=6", "n_splits=5")
            .replace("Split(10)", "Split(5)")
    );
}

#[test]
fn grouped_shrinkage_arguments() {
    let rule = "grouped-shrinkage-arguments";
    let source = r#"from sklego.meta import GroupedClassifier, GroupedRegressor
GroupedClassifier(est, groups=["shop"], shrinkage="relative")
GroupedClassifier(est, groups=g, mystery=1)
GroupedRegressor(est, groups=g, shrinkage="constant", alpha=0.1)
GroupedRegressor(est, groups=g, shrinkage="constant", **options)
GroupedRegressor(est, groups=g, shrinkage="min_n_obs")
GroupedRegressor(est, groups=g, min_n_obs=20, alpha=.5)
"#;
    assert_eq!(marked(rule, source).len(), 6);
    let after = fixed(rule, source);
    assert!(after.contains(r#"GroupedClassifier(est, groups=["shop"])"#));
    assert!(after.contains(r#"shrinkage_kwargs={"alpha": 0.1}"#));
    assert!(after.contains(r#"shrinkage_kwargs={"min_n_obs": 20, "alpha": .5}"#));
    assert_eq!(marked(rule, &after).len(), 2);
}

#[test]
fn log_step_extra_bare() {
    let rule = "log-step-extra-bare";
    let source = "from sklego.pandas_utils import log_step_extra
from sklego import pandas_utils as pu
@log_step_extra
def add_total(frame): return frame
@pu.log_step_extra(len)
def good(frame): return frame
pu.log_step_extra()
log_step_extra()
";
    assert_eq!(
        marked(rule, source),
        ["@log_step_extra", "pu.log_step_extra()", "log_step_extra()"]
    );
    let after = fixed(rule, source);
    assert!(after.contains("import log_step_extra, log_step"));
    assert!(after.ends_with("pu.log_step\nlog_step\n"));
    assert_eq!(marked(rule, &after), ["@log_step_extra"]);
}

#[test]
fn monotonic_spline_without_positive() {
    let rule = "monotonic-spline-without-positive";
    let source = "from sklearn.pipeline import make_pipeline
from sklearn.linear_model import Ridge
from sklego.preprocessing import MonotonicSplineTransformer as Spline
pipe = make_pipeline(Spline(n_knots=5), Ridge(alpha=1.0))
make_pipeline(Spline(), Ridge(positive=False))
make_pipeline(Spline(), Ridge(**params))
make_pipeline(Spline(), Ridge(positive=True))
";
    assert_eq!(marked(rule, source), ["Spline(n_knots=5)", "Spline()"]);
    assert_eq!(
        fixed(rule, source),
        source
            .replace("alpha=1.0", "alpha=1.0, positive=True")
            .replace("positive=False", "positive=True")
    );
}

#[test]
fn outlier_threshold() {
    let rule = "outlier-threshold";
    let source = "from sklearn.base import clone
from sklego.decomposition import PCAOutlierDetection as PCA
from sklego.mixture import GMMOutlierDetector as GMM
pca = PCA(n_components=2)
gmm = GMM(threshold=0.05)
GMM(.1)
GMM(.4, 'quantile')
GMM(.2, 'stddev')
GMM(1.0001)
GMM(1.0)
GMM(2, **params)
clone(PCA())
PCA(*params)
";
    assert_eq!(
        marked(rule, source),
        [
            "PCA(n_components=2)",
            "0.05",
            "GMM(.1)",
            "GMM(.4, 'quantile')",
            "GMM(1.0001)"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("0.05", "1 - 0.05")
            .replace("GMM(.1)", "GMM(1 - .1)")
            .replace("GMM(.4,", "GMM(1 - .4,")
    );
}

#[test]
fn pca_outlier_after_scaler() {
    let rule = "pca-outlier-after-scaler";
    let source = r#"from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler, RobustScaler, PowerTransformer
from sklego.decomposition import PCAOutlierDetection as PCA
from sklego.pipeline import make_debug_pipeline
detector = make_pipeline(StandardScaler(), PCA(n_components=1, threshold=0.05))
make_debug_pipeline(RobustScaler(), PCA(1, .2))
make_pipeline(PowerTransformer(), PCA(2, .3))
make_pipeline(RobustScaler(with_centering=False), PCA(1, .4))
make_pipeline(PowerTransformer(standardize=False), PCA(1, .5))
make_pipeline(StandardScaler(), PCA(n_components=1, threshold=2.0, variant="absolute"))
"#;
    assert_eq!(
        marked(rule, source),
        [
            "PCA(n_components=1, threshold=0.05)",
            "PCA(1, .2)",
            "PCA(2, .3)"
        ]
    );
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn keep_parentheses_required_by_assignment_expressions() {
    let source = "from sklego.meta import GroupedRegressor\nGroupedRegressor(est, groups=g, alpha=(a := 0.1))";
    assert!(fixed("grouped-shrinkage-arguments", source).contains(r#"{"alpha": (a := 0.1)}"#));
    let source = "from sklego.preprocessing import DictMapper\nDictMapper({'a': 0.5}, default=(missing := -1))";
    assert!(fixed("dict-mapper-not-int", source).contains("default=(missing := -1)"));
}

#[test]
fn regression_outlier_column_name() {
    let rule = "regression-outlier-column-name";
    let source = r#"from sklego.meta import RegressionOutlierDetector as Detector
detector = Detector(LinearRegression(), column="y").fit(frame)
Detector(model, 'y').fit(load())
Detector(model, column=position).fit(frame.to_numpy())
Detector(model, 2)
"#;
    assert_eq!(
        marked(rule, source),
        [
            r#"Detector(LinearRegression(), column="y")"#,
            "Detector(model, 'y')"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace(r#"column="y""#, r#"column=frame.columns.get_loc("y")"#)
            .replace(".fit(frame)", ".fit(frame.to_numpy())")
    );
}

#[test]
fn removed_in_sklego() {
    let rule = "removed-in-sklego";
    let source = "from sklego.meta import GroupedEstimator
from sklego.meta import OutlierRemover
from sklego.meta import Thresholder, OutlierRemover as Remover
from sklego.datasets import load_chicken as load
from sklego.meta import DecayEstimator
frame = load(give_pandas=True)
model = DecayEstimator(Ridge(), decay=0.99)
GroupedEstimator(model)
DecayEstimator(model, decay=.2, decay_kwargs=settings)
load(give_pandas=False, as_frame=True)
";
    assert_eq!(
        marked(rule, source),
        [
            "GroupedEstimator",
            "from sklego.meta import OutlierRemover",
            "OutlierRemover",
            "give_pandas=True",
            "decay=0.99",
            "GroupedEstimator",
            "decay=.2",
            "give_pandas=False"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace("GroupedEstimator", "GroupedPredictor")
            .replace(
                "Thresholder, OutlierRemover",
                "Thresholder; from sklego.meta import OutlierRemover"
            )
            .replace(
                "sklego.meta import OutlierRemover",
                "sklego.preprocessing import OutlierRemover"
            )
            .replace("give_pandas=True", "as_frame=True")
            .replace("decay=0.99", r#"decay_kwargs={"decay_rate": 0.99}"#)
    );
    let source = "import sklego.meta.grouped_estimator as old
from sklego.preprocessing.patsytransformer import PatsyTransformer as Formula
try:
    from sklego.linear_model import FairClassifier
except (TypeError, AttributeError):
    from sklego.meta import GroupedEstimator
try:
    import sklego.meta.grouped_estimator
except ValueError:
    pass";
    assert_eq!(
        marked(rule, source),
        [
            "sklego.meta.grouped_estimator",
            "sklego.preprocessing.patsytransformer",
            "PatsyTransformer",
            "sklego.meta.grouped_estimator"
        ]
    );
    assert_eq!(fixed(rule, source), source);
}

#[test]
fn scorer_called_as_metric() {
    let rule = "scorer-called-as-metric";
    let source = r#"from sklearn.metrics import make_scorer as wrap
from sklego.metrics import p_percent_score as fairness
from sklego import metrics
search = GridSearchCV(model, grid, scoring=wrap(fairness("sex")))
fairness(y_test, y_pred)
metrics.equal_opportunity_score(yvalid, pred)
wrap(metrics.subset_score(mask, accuracy), response_method="predict")
fairness("sex")(model, X_test, y_test)
fairness(column, positive)
fairness(y_test, 1)
metrics.correlation_score(labels, predictions)
def local(wrap):
    return wrap(fairness("sex"))
"#;
    assert_eq!(
        marked(rule, source),
        [
            r#"wrap(fairness("sex"))"#,
            "fairness(y_test, y_pred)",
            "metrics.equal_opportunity_score(yvalid, pred)",
            r#"wrap(metrics.subset_score(mask, accuracy), response_method="predict")"#
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source.replacen(r#"wrap(fairness("sex"))"#, r#"fairness("sex")"#, 1)
    );
}

#[test]
fn selector_without_feature_names() {
    let rule = "selector-without-feature-names";
    let source = r#"from sklearn.pipeline import make_pipeline
from sklego.pipeline import DebugPipeline
from sklego.preprocessing import ColumnSelector, ColumnDropper, PandasTypeSelector as Types
pipeline = make_pipeline(ColumnSelector(["age", "fare"]), StandardScaler())
pipeline.set_output(transform="pandas")
DebugPipeline([("pick", Types(include="number", exclude=skip))]).get_feature_names_out()
dropper = make_pipeline(ColumnDropper(columns=["id"]))
dropper.fit(frame).get_feature_names_out()
def shadow(pipeline):
    pipeline.set_output()
"#;
    assert_eq!(
        marked(rule, source),
        [
            r#"pipeline.set_output(transform="pandas")"#,
            r#"DebugPipeline([("pick", Types(include="number", exclude=skip))]).get_feature_names_out()"#,
            "dropper.fit(frame).get_feature_names_out()"
        ]
    );
    let after = fixed(rule, source);
    assert!(after.contains(r#"ColumnTransformer([("keep", "passthrough", ["age", "fare"])])"#));
    let typed = fixed(
        rule,
        &source.replace(
            "from sklearn.pipeline",
            "from sklearn.compose import ColumnTransformer\nfrom sklearn.pipeline",
        ),
    );
    assert!(typed.contains(r#"make_column_selector(dtype_include="number", dtype_exclude=skip)"#));
    assert!(
        typed.contains(r#"ColumnTransformer([("drop", "drop", ["id"])], remainder="passthrough")"#)
    );
}

#[test]
fn superseded_estimator() {
    let rule = "superseded-estimator";
    let source = r#"from sklego.linear_model import QuantileRegression
import sklego.preprocessing as prep
model = QuantileRegression(quantile=0.8)
season = prep.RepeatingBasisFunction(n_periods=12, column="day_of_year")
keep = prep.IdentityTransformer()
prep.IdentityTransformer(check_X=False)
def conflict(FunctionTransformer):
    return prep.IdentityTransformer()
"#;
    assert_eq!(
        marked(rule, source),
        [
            "QuantileRegression(quantile=0.8)",
            r#"prep.RepeatingBasisFunction(n_periods=12, column="day_of_year")"#,
            "prep.IdentityTransformer()",
            "prep.IdentityTransformer()"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace(
                "model =",
                "from sklearn.preprocessing import FunctionTransformer\nmodel ="
            )
            .replace(
                "keep = prep.IdentityTransformer()",
                "keep = FunctionTransformer()"
            )
    );
}

#[test]
fn thresholder_score() {
    let rule = "thresholder-score";
    let source = r#"from sklego.meta import Thresholder as T
from sklearn.model_selection import GridSearchCV, cross_validate as cv
from sklearn.inspection import permutation_importance
search = GridSearchCV(T(LogisticRegression(), threshold=0.5), {"threshold": [0.1, 0.5, 0.9]})
accuracy = T(LogisticRegression(), threshold=0.1).fit(X_train, y_train).score(X_test, y_test)
T(model).score(X, y)
wrapped = T(model)
wrapped.score(X, y)
cv(pipeline(T(model)), X, y,)
permutation_importance(T(model), X, y)
cv(T(model), *data)
cv(T(model), X, **options)
cv(T(model), X, scoring=None)
def shadow(wrapped):
    return wrapped.score(X, y)
"#;
    assert_eq!(
        marked(rule, source),
        [
            r#"GridSearchCV(T(LogisticRegression(), threshold=0.5), {"threshold": [0.1, 0.5, 0.9]})"#,
            "T(LogisticRegression(), threshold=0.1).fit(X_train, y_train).score(X_test, y_test)",
            "T(model).score(X, y)",
            "wrapped.score(X, y)",
            "cv(pipeline(T(model)), X, y,)",
            "permutation_importance(T(model), X, y)"
        ]
    );
    let after = fixed(rule, source);
    assert_eq!(after.matches(r#"scoring="accuracy""#).count(), 3);
    assert_eq!(marked(rule, &after).len(), 3);
}

#[test]
fn unseeded_random_estimator() {
    let rule = "unseeded-random-estimator";
    let source = r#"from sklego.dummy import RandomRegressor
from sklego.preprocessing import RandomAdder as Add
baseline = RandomRegressor(strategy="normal")
Add(1,)
Add(*args)
Add(**options)
Add(1, seed)
RandomRegressor(random_state=None)
"#;
    assert_eq!(
        marked(rule, source),
        [r#"RandomRegressor(strategy="normal")"#, "Add(1,)"]
    );
    assert_eq!(
        fixed(rule, source),
        source
            .replace(
                r#"strategy="normal""#,
                r#"strategy="normal", random_state=0"#
            )
            .replace("Add(1,)", "Add(1, random_state=0)")
    );
    for file in [
        "tests/example.py",
        "pkg/tests/sub/model.py",
        "test_model.py",
        "pkg/model_test.py",
        "conftest.py",
    ] {
        assert!(
            xpx::check_source(source, Path::new(file), &rule_set(rule))
                .diagnostics
                .is_empty(),
            "{file}"
        );
    }
}

#[test]
fn zero_inflated_roles() {
    let rule = "zero-inflated-roles";
    let source = "from sklego.meta import ZeroInflatedRegressor as Zero
from sklearn.linear_model import LinearRegression as Linear
model = Zero(Linear(), LogisticRegression())
Zero(classifier=KernelRidge(), regressor=Ridge())
Zero(CustomClassifier(), regressor=nb.GaussianNB())
Zero(classifier=NuSVR(), regressor=LinearSVC())
Zero(LogisticRegressionCV(), ElasticNetCV())
Zero(classifier, regressor)
Zero(LassoCV(),  # keep
     SVC())
def shadow(Zero):
    return Zero(Linear(), LogisticRegression())
";
    assert_eq!(
        marked(rule, source),
        [
            "Zero(Linear(), LogisticRegression())",
            "Zero(classifier=KernelRidge(), regressor=Ridge())",
            "Zero(CustomClassifier(), regressor=nb.GaussianNB())",
            "Zero(classifier=NuSVR(), regressor=LinearSVC())",
            "Zero(classifier=NuSVR(), regressor=LinearSVC())",
            "Zero(LassoCV(),  # keep\n     SVC())",
            "Zero(LassoCV(),  # keep\n     SVC())"
        ]
    );
    assert_eq!(
        fixed(rule, source),
        source.replacen(
            "Zero(Linear(), LogisticRegression())",
            "Zero(classifier=LogisticRegression(), regressor=Linear())",
            1
        )
    );
}

#[test]
fn audit8c_sklego_regressions() {
    // 1. Multiline parenthesized alias in OutlierRemover split stays valid Python.
    let multiline = "\
from sklego.meta import (
    OutlierRemover as
    OR,
    Thresholder,
)
";
    let out = fixed("removed-in-sklego", multiline);
    assert!(out.contains(
        "from sklego.meta import Thresholder; from sklego.preprocessing import OutlierRemover as OR"
    ));
    assert!(ruff_python_parser::parse_module(&out).is_ok());

    // 2. Late / conditional import in eager scope withholds IdentityTransformer fix.
    let late_from = "\
from sklego.preprocessing import IdentityTransformer
x = IdentityTransformer()
from sklearn.preprocessing import StandardScaler
";
    assert_eq!(
        marked("superseded-estimator", late_from),
        ["IdentityTransformer()"]
    );
    assert_eq!(fixed("superseded-estimator", late_from), late_from);

    // 3. Pipeline assigned in module scope where ColumnTransformer is shadowed at module scope
    //    must withhold fix even when `.set_output()` is called inside a function.
    let shadowed = "\
from sklearn.pipeline import make_pipeline
from sklego.preprocessing import ColumnSelector
ColumnTransformer = object
pipe = make_pipeline(ColumnSelector(['a']))
def run():
    return pipe.set_output(transform='pandas')
";
    assert_eq!(
        marked("selector-without-feature-names", shadowed),
        ["pipe.set_output(transform='pandas')"]
    );
    assert_eq!(fixed("selector-without-feature-names", shadowed), shadowed);
}

#[test]
fn interval_encoder_preserves_the_method_and_distinguishes_invalid_spans() {
    let rule = "interval-encoder-ignored-span";
    let source = r#"from sklego.preprocessing import IntervalEncoder as Encode
import sklego as lego
Encode((8), (.5), ("decreasing"))
Encode(8, -0.5, method="normal")
Encode(span=0, n_chunks=8)
Encode(8, 0, m := "normal")
Encode(8, 1, "normal")
Encode(8, *args, method="increasing")
other.IntervalEncoder(8, 0)
def f(Encode):
    Encode(8, 0)
lego = other
lego.IntervalEncoder(8, 0)
"#;
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.severity)
            .collect::<Vec<_>>(),
        [
            Severity::Warning,
            Severity::Error,
            Severity::Error,
            Severity::Error
        ]
    );
    assert_eq!(apply_fixes(source, &result.diagnostics, false).1, 0);
    let (output, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 4);
    assert!(output.contains(r#"Encode(8, method=(m := "normal"))"#));
    assert!(output.contains(r#"Encode((8), method=("decreasing"))"#));
    assert!(output.contains(r#"Encode(8, method="normal")"#));
    assert_eq!(marked(rule, &output), [] as [&str; 0]);
}
