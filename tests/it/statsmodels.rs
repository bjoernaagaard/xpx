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
    a = sm.OLS(y, X, weights=weights)
    b = smf.ols(\"y ~ x\", data, weights=weights)
    c = OLS(y, X, weights=weights)
    e = sm.OLS(y, X, \"drop\", weights=weights)
    d = smf.ols(\"y ~ x + x**2 + (a + b)**2 + I(z + a**2)\", data)
    ok1 = smf.ols(\"y ~ x**1 + I(x**2)\", data)
    ok2 = smf.ols(f\"y ~ {data} + x**2\", data)
    ok3 = smf.ols(\"y ~ x**02\", data)
    return a, b, c, d, e, ok1, ok2, ok3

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
            (9, "statsmodels/ols-ignored-weights"),
            (10, "statsmodels/statsmodels-formula-power-term"),
        ]
    );
    // 3rd positional arg on `OLS` (`missing`) would collide with `WLS`'s positional `weights`.
    assert!(res.diagnostics[3].fix.is_none());

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("a = sm.WLS(y, X, weights=weights)"));
    assert!(fixed.contains("b = smf.wls(\"y ~ x\", data, weights=weights)"));
    assert!(fixed.contains("from statsmodels.api import OLS, WLS"));
    assert!(fixed.contains("c = WLS(y, X, weights=weights)"));
    assert!(fixed.contains("e = sm.OLS(y, X, \"drop\", weights=weights)"));
    assert!(fixed.contains("d = smf.ols(\"y ~ x + I(x**2) + (a + b)**2 + I(z + a**2)\", data)"));
    let remaining: Vec<usize> = check(&fixed)
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(remaining, vec![9]);
}

#[test]
fn glm_logged_exposure_handles_simple_complex_positional_offset_walrus_and_shadowing() {
    let source = "\
from math import log
import numpy as np
import statsmodels.api as sm
import statsmodels.formula.api as smf

def run(y, X, data, exposure, buf, opts):
    a = sm.GLM(y, X, exposure=np.log(exposure))
    b = sm.GLM(y, X, sm.families.Poisson(), None, log(2))
    c = sm.GLM(y, X, exposure=np.log(exposure, out=buf))
    d = sm.GLM(y, X, sm.families.Poisson(), None, exposure=np.log(exposure, out=buf))
    e = sm.GLM(y, X, exposure=np.log(exposure, out=buf), **opts)
    f = sm.GLM(y, X, exposure=np.log(v := exposure))
    g = smf.glm(\"y ~ x\", data, None, None, sm.families.Poisson(), None, exposure=np.log(exposure, out=buf))
    ok = sm.GLM(y, X, exposure=exposure)
    return a, b, c, d, e, f, g, ok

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
    assert_eq!(lines, vec![7, 8, 9, 10, 11, 12, 13]);
    // Positional offset (lines 10, 13) and unpacked kwargs (line 11) must not emit `offset=` rename.
    assert!(res.diagnostics[3].fix.is_none());
    assert!(res.diagnostics[4].fix.is_none());
    assert!(res.diagnostics[6].fix.is_none());

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("a = sm.GLM(y, X, exposure=exposure)"));
    assert!(fixed.contains("b = sm.GLM(y, X, sm.families.Poisson(), None, 2)"));
    assert!(fixed.contains("c = sm.GLM(y, X, offset=np.log(exposure, out=buf))"));
    assert!(fixed.contains("f = sm.GLM(y, X, exposure=(v := exposure))"));
    let after = check(&fixed);
    assert!(after.syntax_error.is_none());
    let remaining: Vec<usize> = after
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(remaining, vec![10, 11, 13]);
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
    model.fit().params = p
    del model.fit().params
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
            (15, "statsmodels/deprecated-var-seed"),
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
    assert!(fixed.contains("p = model.fit(params_only=True).params"));
    assert!(fixed.contains("sim = res.simulate_var(steps=10, rng=42)"));
    assert!(check(&fixed).diagnostics.is_empty());
}
