use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn md_rule(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid model_diagnostics rule selector")
}

#[test]
fn decompose_custom_missing_functional_detects_and_fixes_known_metrics() {
    let source = "\
from model_diagnostics.scoring import SquaredError, decompose
import sklearn.metrics as metrics
from sklearn.metrics import mean_absolute_error, mean_squared_error

decompose(y_val, y_pred, scoring_function=lambda y, p, w: (y - p) ** 2)
decompose(y_val, y_pred, scoring_function=mean_squared_error, functional=None)
decompose(y_val, y_pred, scoring_function=mean_absolute_error)
decompose(y_val, y_pred, scoring_function=metrics.mean_pinball_loss)
decompose(y_val, y_pred, scoring_function=SquaredError())
decompose(y_val, y_pred, scoring_function=mean_squared_error, functional=\"mean\")
decompose(y_val, y_pred, scoring_function=mean_squared_error, **kwargs)
";
    let rule_set = md_rule("model_diagnostics/decompose-custom-missing-functional");
    let res = xpx::check_source(source, Path::new("eval.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![5, 6, 7, 8]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 3);
    assert!(fixed.contains("functional=\"mean\")"));
    assert!(fixed.contains("scoring_function=mean_absolute_error, functional=\"median\")"));
    assert!(fixed.contains("scoring_function=metrics.mean_pinball_loss, functional=\"quantile\")"));
}

#[test]
fn diagnostics_on_training_rows_covers_positional_and_keyword_variants() {
    let source = "\
from model_diagnostics.calibration import compute_bias, plot_reliability_diagram
from model_diagnostics.scoring import SquaredError, decompose
from model_diagnostics.xai import compute_permutation_importance, plot_permutation_importance

decompose(y_train, y_pred, scoring_function=SquaredError())
compute_bias(y_obs=training_y, y_pred=y_pred)
plot_reliability_diagram(y_trn, y_pred)
compute_permutation_importance(model.predict, X_train, y_train, rng=0)
plot_permutation_importance(model.predict, X=X_val, y=y_fit, rng=0)
decompose(y_train_val, y_pred, scoring_function=SquaredError())
decompose(y_oof, y_pred, scoring_function=SquaredError())
compute_permutation_importance(model.predict, X_cal, y_cal, rng=0)
";
    let rule_set = md_rule("model_diagnostics/diagnostics-on-training-rows");
    let res = xpx::check_source(source, Path::new("eval.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![5, 6, 7, 8, 9]);
}

#[test]
fn invalid_functional_or_level_validates_syntax_and_fixes() {
    let source = "\
from model_diagnostics.scoring import (
    ElementaryScore,
    HomogeneousExpectileScore,
    PinballLoss,
    decompose,
    identification_function,
)

decompose(y_val, y_pred, functional=\"mode\")
ElementaryScore(a=0, functional=\"variance\")
identification_function(y_val, y_pred, functional=\"quantile\", level=1e-0)
PinballLoss(level=0)
PinballLoss(level=90)
PinballLoss(level=0.)
PinballLoss(level=.0)
PinballLoss(level=0e2)
PinballLoss(level=1_0.0)
PinballLoss(level=0.5e1)
PinballLoss(level=.1e+2)
PinballLoss(level=-0.5)
PinballLoss(level=-1)
PinballLoss(level=+1.0)
HomogeneousExpectileScore(degree=2, level=+1)
PinballLoss(level=0.5)
PinballLoss(level=.5)
PinballLoss(level=0.0_5)
PinballLoss(level=5e-1)
PinballLoss(level=0.05e1)
PinballLoss(level=+0.5)
PinballLoss(level=-dynamic_level)
PinballLoss(level=--0.5)
PinballLoss(level=0.05e2)
PinballLoss(level=10e-1)
";
    let rule_set = md_rule("model_diagnostics/invalid-functional-or-level");
    let res = xpx::check_source(source, Path::new("eval.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(
        lines,
        vec![9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23]
    );

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 15);
    let after = xpx::check_source(&fixed, Path::new("eval.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn unseeded_stochastic_diagnostics_fixes_and_ignores_tests() {
    let source = "\
from model_diagnostics.calibration import compute_marginal
from model_diagnostics.xai import compute_partial_dependence, compute_permutation_importance

compute_permutation_importance(model.predict, X_val, y_val)
compute_marginal(y_val, y_pred, X_val, feature_name=\"x0\", n_max=500, rng=None)
compute_partial_dependence(model.predict, X_val, features=\"x0\", rng=(None))
compute_permutation_importance(model.predict, X_val, y_val, rng=0)
compute_permutation_importance(model.predict, X_val, y_val, random_state=0)
compute_permutation_importance(model.predict, *args)
compute_permutation_importance(model.predict, X_val, y_val, **kwargs)
";
    let rule_set = md_rule("model_diagnostics/unseeded-stochastic-diagnostics");
    let res = xpx::check_source(source, Path::new("eval.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5, 6]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 3);
    let after = xpx::check_source(&fixed, Path::new("eval.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());

    for ignored in [
        "tests/eval.py",
        "pkg/test_eval.py",
        "pkg/eval_test.py",
        "conftest.py",
    ] {
        let ignored_res = xpx::check_source(source, Path::new(ignored), &rule_set);
        assert!(
            ignored_res.diagnostics.is_empty(),
            "expected no diagnostics for ignored test path {ignored}"
        );
    }
}

#[test]
fn weights_keyword_argument_renames_sample_weight_and_random_state() {
    let source = "\
from model_diagnostics.scoring import SquaredError, decompose
from model_diagnostics.xai import compute_permutation_importance

decompose(y_val, y_pred, sample_weight=w_val, scoring_function=SquaredError())
compute_permutation_importance(model.predict, X_val, y_val, sample_weight=w_val, random_state=0)
decompose(y_val, y_pred, weights=w_val, sample_weight=w_val)
compute_permutation_importance(model.predict, X_val, y_val, rng=0, random_state=0)
";
    let rule_set = md_rule("model_diagnostics/weights-keyword-argument");
    let res = xpx::check_source(source, Path::new("eval.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![4, 5, 5]);

    let (fixed, applied) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(applied, 3);
    assert!(
        fixed.contains("decompose(y_val, y_pred, weights=w_val, scoring_function=SquaredError())")
    );
    assert!(fixed.contains(
        "compute_permutation_importance(model.predict, X_val, y_val, weights=w_val, rng=0)"
    ));
    let after = xpx::check_source(&fixed, Path::new("eval.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn audit4b_decompose_custom_ignores_non_sklearn_metrics() {
    let source = "\
from model_diagnostics.scoring import decompose
from unrelated import mean_squared_error as mse

decompose(y_val, y_pred, scoring_function=mse)
";
    let rule_set = md_rule("model_diagnostics/decompose-custom-missing-functional");
    let res = xpx::check_source(source, Path::new("eval.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    assert!(res.diagnostics.is_empty());
}
