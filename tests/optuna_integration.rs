use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("optuna_integration/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("integrations.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn deprecated_integration_classes_rewrites_pycma_and_flags_callbacks() {
    let source = r"import optuna_integration
from optuna_integration import (
    CometCallback,
    MLflowCallback,
    PyCmaSampler,
    TensorBoardCallback,
    TensorFlowPruningHook,
    TrackioCallback,
    XGBoostPruningCallback,
)

def build(trial):
    a = PyCmaSampler(seed=0)
    b = MLflowCallback()
    c = optuna_integration.WeightsAndBiasesCallback()
    d = TensorBoardCallback('logs', metric_name='rmse')
    e = CometCallback()
    f = TrackioCallback()
    g = TensorFlowPruningHook(trial, None, 'loss', 10)
    ok = XGBoostPruningCallback(trial, 'validation-rmse')
    return a, b, c, d, e, f, g, ok
";
    let diags = check("deprecated-integration-classes", source);
    assert_eq!(diags.len(), 7);
    assert!(diags[0].fix.is_some());
    assert!(diags[1..].iter().all(|d| d.fix.is_none()));

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("import optuna\n"));
    assert!(fixed.contains("a = optuna.samplers.CmaEsSampler(seed=0)"));
    assert_eq!(check("deprecated-integration-classes", &fixed).len(), 6);
}
