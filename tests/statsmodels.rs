use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn check(source: &str) -> xpx::FileCheckResult {
    let rules = RuleSet::from_selectors(&["statsmodels".to_string()], &[]).expect("valid pack");
    xpx::check_source(source, Path::new("sample.py"), &rules)
}

#[test]
fn ols_ignored_weights_and_formula_power_term_autofix_cleanly() {
    let source = "\
import statsmodels.api as sm
import statsmodels.formula.api as smf
from statsmodels.api import OLS

def run(y, X, data, weights):
    sm.OLS(y, X, weights=weights)
    smf.ols(\"y ~ x\", data, weights=weights)
    OLS(y, X, weights=weights)
    smf.ols(\"y ~ x + x**2 + (a + b)**2 + I(z + a**2)\", data)
    smf.ols(\"y ~ x**1 + I(x**2)\", data)
    smf.ols(f\"y ~ {data} + x**2\", data)

def shadowed(sm, smf, y, X, data, weights):
    sm.OLS(y, X, weights=weights)
    smf.ols(\"y ~ x**2\", data)
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let hits: Vec<(usize, &str)> = res
        .diagnostics
        .iter()
        .map(|d| (d.location.line.get(), d.rule.id))
        .collect();
    assert_eq!(
        hits,
        vec![
            (6, "statsmodels/ols-ignored-weights"),
            (7, "statsmodels/ols-ignored-weights"),
            (8, "statsmodels/ols-ignored-weights"),
            (9, "statsmodels/statsmodels-formula-power-term"),
        ]
    );

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("sm.WLS(y, X, weights=weights)"));
    assert!(fixed.contains("smf.wls(\"y ~ x\", data, weights=weights)"));
    assert!(fixed.contains("from statsmodels.api import OLS, WLS"));
    assert!(fixed.contains("WLS(y, X, weights=weights)"));
    assert!(fixed.contains("smf.ols(\"y ~ x + I(x**2) + (a + b)**2 + I(z + a**2)\", data)"));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn glm_logged_exposure_handles_simple_complex_and_shadowed_log() {
    let source = "\
from math import log
import numpy as np
import statsmodels.api as sm

def run(y, X, exposure, buf):
    sm.GLM(y, X, exposure=np.log(exposure))
    sm.GLM(y, X, sm.families.Poisson(), None, log(2))
    sm.GLM(y, X, exposure=np.log(exposure, out=buf))
    sm.GLM(y, X, exposure=exposure)

def shadowed(np, y, X, exposure):
    sm.GLM(y, X, exposure=np.log(exposure))
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![6, 7, 8]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 3);
    assert!(fixed.contains("sm.GLM(y, X, exposure=exposure)"));
    assert!(fixed.contains("sm.GLM(y, X, sm.families.Poisson(), None, 2)"));
    assert!(fixed.contains("sm.GLM(y, X, offset=np.log(exposure, out=buf))"));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn removed_tsa_rolling_fit_and_deprecated_var_seed_autofix() {
    let source = "\
import statsmodels.api as sm
from statsmodels.regression.rolling import RollingOLS
from statsmodels.tsa.ar_model import AutoReg
from statsmodels.tsa.stattools import grangercausalitytests, kpss

def run(y, X, series):
    AutoReg(y, lags=2, old_names=True)
    grangercausalitytests(series, maxlag=2, verbose=False)
    kpss(y, nlags=None, result_object=True)
    model = RollingOLS(y, X, window=12)
    p = model.fit().params
    res = sm.tsa.VAR(series).fit(1)
    sim = res.simulate_var(steps=10, seed=42)
    return p, sim
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let hits: Vec<(usize, &str)> = res
        .diagnostics
        .iter()
        .map(|d| (d.location.line.get(), d.rule.id))
        .collect();
    assert_eq!(
        hits,
        vec![
            (7, "statsmodels/removed-tsa-arguments"),
            (8, "statsmodels/removed-tsa-arguments"),
            (9, "statsmodels/removed-tsa-arguments"),
            (11, "statsmodels/rolling-fit-params-only"),
            (13, "statsmodels/deprecated-var-seed"),
        ]
    );

    // Safe mode leaves all unsafe fixes untouched (including version-gated deprecated-var-seed).
    let (safe_out, safe_count) = apply_fixes(source, &res.diagnostics, false);
    assert_eq!(safe_count, 0);
    assert_eq!(safe_out, source);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 5);
    assert!(fixed.contains("AutoReg(y, lags=2)"));
    assert!(fixed.contains("grangercausalitytests(series, maxlag=2)"));
    assert!(fixed.contains("kpss(y, nlags=\"auto\", result_object=True)"));
    assert!(fixed.contains("model.fit(params_only=True).params"));
    assert!(fixed.contains("res.simulate_var(steps=10, rng=42)"));
    assert!(check(&fixed).diagnostics.is_empty());
}
