#![cfg(feature = "typed")]

use std::path::Path;

use ruff_diagnostics::Applicability;
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::RuleSet;
use xpx::types::{TypeUncertainty, check_source_hermetic};

const RULES: &[&str] = &[
    "lightgbm/dart-early-stopping",
    "lightgbm/deprecated-eval-set",
    "lightgbm/predict-disabled-shape-check",
    "lightgbm/removed-training-keyword",
    "lightgbm/sample-weight-without-eval-weight",
    "xgboost/dmatrix-rebuilt-for-predict",
    "xgboost/native-predict-after-early-stopping",
    "xgboost/removed-fit-keywords",
    "xgboost/sample-weight-without-eval-weight",
    "sklearn/class-weight-balanced-uncalibrated",
    "sklearn/transformed-target-pipeline-weight",
    "statsmodels/compare-f-test-robust-covariance",
];

fn check(source: &str, versions: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(
        &RULES.iter().map(|&s| s.to_owned()).collect::<Vec<_>>(),
        &[],
    )
    .unwrap();
    let config = Config::parse_xpx_toml(versions, Path::new("."), None).unwrap();
    let result = check_source_hermetic(source, Path::new("models.py"), &rules, &config);
    assert!(result.io_error.is_none(), "{:?}", result.io_error);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    for d in &result.diagnostics {
        assert!(d.rule.requires_types());
        assert!(!d.evidence.is_empty(), "{}", d.rule.id);
        for proof in &d.evidence {
            assert_ne!(&source[proof.range], "");
            assert!(proof.origin.is_none());
            let Fact::Type(ty) = &proof.fact else {
                panic!("missing type for {}", d.rule.id)
            };
            assert!(ty.matched && ty.uncertainty == TypeUncertainty::None);
            assert!(ty.display_summary.is_some());
        }
        if let Some(fix) = &d.fix {
            assert_eq!(fix.applicability(), Applicability::Unsafe);
            assert_eq!(apply_fixes(source, std::slice::from_ref(d), false).1, 0);
        }
    }
    result.diagnostics
}

#[test]
fn estimator_proofs_and_fixes_survive_aliases_and_fit_chains() {
    let source = r#"
from lightgbm import LGBMClassifier as Classifier, early_stopping as stop
from xgboost import XGBRFRegressor, train, DMatrix
from sklearn.compose import TransformedTargetRegressor as TTR
from sklearn.pipeline import Pipeline
from sklearn.linear_model import Ridge
from sklearn.ensemble import RandomForestClassifier as RF
from sklearn.model_selection import cross_validate as score
from statsmodels.formula.api import ols

Classifier(boost="dart").fit(x, y, callbacks=[stop(stopping_rounds=4)])
Classifier().fit(x, y, eval_set=[(valid, labels)])
Classifier().fit(x, y).predict_proba(x, predict_disable_shape_check=("true"))
Classifier().fit(x, y, verbose=False)
Classifier().fit(x, y, sample_weight=w, eval_y=y)
booster = train({}, data)
for batch in batches:
    booster.predict(DMatrix(batch))
stopped = train({}, data, early_stopping_rounds=0b10, callbacks=())
stopped.inplace_predict(x)
XGBRFRegressor().fit(x, y, eval_metric="rmse", eval_set=v, callbacks=[])
XGBRFRegressor().fit(x, y, sample_weight=w, eval_set=v)
score(estimator=RF(class_weight="balanced_subsample"), X=x, scoring="neg_brier_score")
pipe = Pipeline([("ridge", Ridge())])
TTR(regressor=pipe).fit(x, y, sample_weight=w)
ols("y ~ x", df).fit().compare_f_test(ols("y ~ 1", df).fit().get_robustcov_results())
"#;
    let reports = check(source, "");
    let ids = reports.iter().map(|d| d.rule.id).collect::<Vec<_>>();
    assert_eq!(ids, RULES);
    assert_eq!(&source[reports[1].range], "eval_set=[(valid, labels)]");
    assert_eq!(&source[reports[2].range], "(\"true\")");
    assert_eq!(&source[reports[3].range], "verbose=False");
    assert_eq!(reports.last().unwrap().evidence.len(), 2);
    for report in &reports {
        if report.rule.fix_safety == xpx::registry::FixSafety::None {
            assert!(report.fix.is_none());
            continue;
        }
        let (fixed, count) = apply_fixes(source, std::slice::from_ref(report), true);
        assert_eq!(count, 1, "{}", report.rule.id);
        assert!(
            !check(&fixed, "")
                .iter()
                .any(|d| d.rule.id == report.rule.id),
            "{fixed}"
        );
    }
}

#[test]
fn ambiguous_reaching_definitions_and_shadowed_imports_stay_quiet() {
    let source = r#"
import lightgbm as lgb
import xgboost as xgb
from sklearn.linear_model import LogisticRegression as LR
from sklearn.metrics import log_loss
from sklearn.pipeline import make_pipeline
from sklearn.compose import TransformedTargetRegressor
import statsmodels.api as sm

def uncertain(model: lgb.LGBMModel | xgb.XGBModel, untyped, flag, batches):
    model.fit(x, y, sample_weight=w, eval_set=v, verbose=False)
    untyped.fit(x, y, eval_set=v, sample_weight=w, callbacks=[], verbose=False)
    untyped.predict(x, predict_disable_shape_check=True)
    if flag:
        m = lgb.LGBMClassifier(boost="dart")
        b = xgb.train({}, d, early_stopping_rounds=3)
        f = sm.OLS(y, x).fit(cov_type="HC0")
        c = LR(class_weight="balanced")
        t = TransformedTargetRegressor(regressor=make_pipeline(model))
    else:
        m = lgb.LGBMClassifier()
        b = xgb.train({"booster":"gblinear"}, d)
        f = sm.OLS(y, x).fit()
        c = LR()
        t = TransformedTargetRegressor(regressor=model)
    m.fit(x, y, callbacks=[lgb.early_stopping(2)])
    for batch in batches:
        b.predict(xgb.DMatrix(batch))
    f.compare_f_test(sm.OLS(y, z).fit())
    log_loss(y, c.predict_proba(x))
    t.fit(x, y, sample_weight=w)

def shadow(lgb, xgb, LR, sm, TransformedTargetRegressor, batches):
    lgb.train({"boost":"dart","early_stopping":3}, data, verbose_eval=False)
    lgb.LGBMModel().fit(x, y, sample_weight=w, eval_set=v)
    lgb.Booster().predict(x, predict_disable_shape_check=True)
    xgb.XGBClassifier().fit(x, y, callbacks=[], sample_weight=w, eval_set=v)
    booster = xgb.train({}, d, early_stopping_rounds=1)
    for batch in batches:
        booster.predict(xgb.DMatrix(batch))
    log_loss(y, LR(class_weight="balanced").predict_proba(x))
    TransformedTargetRegressor(regressor=make_pipeline(model)).fit(x, y, sample_weight=w)
    sm.OLS(y, x).fit(cov_type="HC3").compare_f_test(sm.OLS(y, z).fit())
"#;
    assert!(check(source, "").is_empty());
}

#[test]
fn declared_api_floors_and_guarded_legacy_branches() {
    let source = r#"
import lightgbm as l
import xgboost as x
l.train({}, d, verbose_eval=False)
l.cv({}, d, feature_name=names)
l.LGBMRegressor().fit(a, b, eval_set=validation)
x.XGBRanker().fit(a, b, early_stopping_rounds=2)
if x.__version__ < "2.1.0":
    x.XGBRanker().fit(a, b, callbacks=[])
if l.__version__.startswith("4.5."):
    l.cv({}, d, categorical_feature=cols)
    l.LGBMRanker().fit(a, b, eval_set=validation)
"#;
    for (lightgbm, xgboost, expected) in [
        ("<4", "<2.1", vec![]),
        ("==4.0", "==2.0.3", vec![4]),
        (">=4.6", ">=2.1", vec![4, 5, 7]),
        (">=4.7", ">=2.1.0", vec![4, 5, 6, 7]),
    ] {
        let config = format!("[library-versions]\nlightgbm='{lightgbm}'\nxgboost='{xgboost}'");
        let reports = check(source, &config);
        assert_eq!(
            reports
                .iter()
                .map(|d| d.location.line.get())
                .collect::<Vec<_>>(),
            expected,
            "{config}"
        );
    }
}

#[test]
fn migrations_preserve_other_options_and_deferred_failures() {
    let source = r#"
import lightgbm as lgb
import xgboost as xgb
lgb.train({}, data, categorical_feature=cols, callbacks=cb, feature_name=names)
try:
    train = lambda: xgb.XGBModel().fit(x, y, eval_metric="rmse", callbacks=[])
except TypeError:
    pass
"#;
    let reports = check(source, "");
    assert_eq!(reports.len(), 2);
    let (fixed, count) = apply_fixes(source, &reports, true);
    assert_eq!(count, 2);
    assert!(
        fixed.contains("lgb.train({}, data, callbacks=cb)"),
        "{fixed}"
    );
    assert!(
        fixed.contains(r#"xgb.XGBModel(eval_metric="rmse", callbacks=[]).fit(x, y)"#),
        "{fixed}"
    );
    assert!(check(&fixed, "").is_empty());
}

#[test]
fn prediction_ranges_callbacks_and_loop_bindings() {
    let source = r"
import xgboost as x
m = x.train({}, data, early_stopping_rounds=0o7, callbacks=None)
m.predict(data,)
m.inplace_predict(data, # keep
)
m.predict()
m.predict(data, **options)
m.inplace_predict(data, (0, 0))
m.predict(data, True, False, False, False, False, True, False, (0, 0))
n = x.train({}, data, early_stopping_rounds=3, callbacks=[other])
n.predict(data)
q = x.train({}, data, early_stopping_rounds=0)
q.predict(data)
for batch in batches:
    batch = next(other)
    q.predict(x.DMatrix(batch))
";
    let reports = check(source, "");
    assert_eq!(reports.len(), 3, "{reports:#?}");
    assert!(
        reports
            .iter()
            .all(|d| d.rule.name == "native-predict-after-early-stopping" && d.fix.is_none())
    );
}

#[test]
fn scoring_uses_reaching_predictions_and_respects_routing() {
    let source = r"
from sklearn.linear_model import LogisticRegression as LR
from sklearn.metrics import brier_score_loss as loss
from sklearn.compose import TransformedTargetRegressor as TTR
from sklearn.pipeline import make_pipeline
from sklearn import set_config
set_config(enable_metadata_routing=True)
TTR(regressor=make_pipeline(reg)).fit(x, y, sample_weight=w)
model = LR(class_weight={1:5}).fit(x,y)
probs = model.predict_proba(x)
probs = calibrated
loss(y, probs)
scores = model.predict_proba(x)[:, 1]
loss(y, scores[:])
loss(y, scores)
";
    let reports = check(source, "");
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert_eq!(
        &source[reports[0].range],
        "scores = model.predict_proba(x)[:, 1]"
    );
    let (fixed, _) = apply_fixes(source, &reports, true);
    assert!(fixed.contains("from sklearn.calibration import CalibratedClassifierCV"));
    assert!(fixed.contains("CalibratedClassifierCV(LR(class_weight={1:5}), cv=5).fit(x,y)"));
}
