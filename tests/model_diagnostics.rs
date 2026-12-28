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
