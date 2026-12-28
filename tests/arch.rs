//! Focused `arch` cases: the spec examples and the variants that the golden samples do not reach.

use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::diagnostics::Applicability;
use xpx::registry::RuleSet;

fn rule_set(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("arch/{rule}")], &[]).expect("rule must be registered")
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

fn assert_silent(rule: &str, source: &str) {
    assert_eq!(marked(rule, source), [""; 0], "{source}");
}

fn messages(rule: &str, source: &str) -> Vec<String> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    result.diagnostics.into_iter().map(|d| d.message).collect()
}

fn applicabilities(rule: &str, source: &str) -> Vec<Option<Applicability>> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    result
        .diagnostics
        .iter()
        .map(|d| d.fix.as_ref().map(xpx::diagnostics::Fix::applicability))
        .collect()
}

/// Apply one pass of every fix and check that the result parses.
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
fn opt_bandwidth_is_replaced_on_finite_kernels_only() {
    let rule = "opt-bandwidth-as-bandwidth";
    let source = "\
from arch.covariance.kernel import Andrews, Bartlett
import arch.covariance.kernel
first = Bartlett(returns)
again = Bartlett(returns, bandwidth=first.opt_bandwidth)
dotted = arch.covariance.kernel.TukeyParzen(returns, bandwidth=first.opt_bandwidth)
equal = Andrews(returns, bandwidth=first.opt_bandwidth)
other = first.opt_bandwidth
";
    assert_eq!(
        marked(rule, source),
        [
            "bandwidth=first.opt_bandwidth",
            "bandwidth=first.opt_bandwidth"
        ]
    );
    assert!(messages(rule, source)[1].contains("arch.covariance.kernel.TukeyParzen uses"));
    let output = fixed(rule, source);
    assert!(output.contains("again = Bartlett(returns, bandwidth=first.bandwidth)\n"));
    assert!(output.contains("equal = Andrews(returns, bandwidth=first.opt_bandwidth)\n"));
}

#[test]
fn fit_in_a_loop_gets_disp_off() {
    let rule = "fit-output-in-loop";
    let source = "\
from arch import arch_model
for end in range(1000, len(returns)):
    res = arch_model(returns.iloc[:end]).fit()
while more():
    res = arch_model(returns).fit(
        update_freq=0,  # every step
    )
";
    assert_eq!(
        fixed(rule, source),
        "\
from arch import arch_model
for end in range(1000, len(returns)):
    res = arch_model(returns.iloc[:end]).fit(disp=\"off\")
while more():
    res = arch_model(returns).fit(
        update_freq=0, disp=\"off\"  # every step
    )
"
    );
}

#[test]
fn fit_with_unseen_or_given_disp_is_left_alone() {
    let source = "\
from arch import arch_model
am = arch_model(returns)
am.fit()
for i in range(3):
    am.fit(1, \"off\")
    am.fit(disp=False)
    am.fit(*args)
    am.fit(**kwargs)
    other.fit()

    def later():
        return am.fit()
";
    assert_silent("fit-output-in-loop", source);
}

#[test]
fn decimal_returns_are_multiplied() {
    let rule = "unscaled-returns";
    let source = "\
from arch import arch_model
returns = prices.pct_change().dropna()
res = arch_model(returns).fit(disp=\"off\")
";
    assert_eq!(
        fixed(rule, source),
        "\
from arch import arch_model
returns = prices.pct_change().dropna()
res = arch_model((returns) * 100).fit(disp=\"off\")
"
    );
}

#[test]
fn every_form_of_decimal_returns_is_read() {
    let rule = "unscaled-returns";
    for series in [
        "p.pct_change()",
        "np.log(p).diff()[1:]",
        "p.apply(np.log).diff().dropna()",
        "np.log(p / p.shift(1)).dropna()",
        "(np.log(p) - np.log(p.shift(1))).dropna()",
        "np.log(p) - np.log(p).shift(1)",
        "p.pct_change().iloc[1:].to_numpy()",
    ] {
        let source = format!("from arch.univariate import ZeroMean\nZeroMean(y={series})\n");
        assert_eq!(marked(rule, &source).len(), 1, "{series}");
    }
    for series in [
        "p.pct_change() * 100",
        "p.pct_change().mul(100).dropna()",
        "p.pct_change() / p.pct_change().std()",
        "np.log(p)",
        "p.diff()",
        "scale(p.pct_change())",
        "p.pct_change(), rescale=False",
        "p.pct_change(), **options",
    ] {
        let source = format!("from arch.univariate import ZeroMean\nZeroMean({series})\n");
        assert_silent(rule, &source);
    }
}

#[test]
fn a_column_that_is_rescaled_anywhere_is_left_alone() {
    let rule = "unscaled-returns";
    let decimal = "\
from arch import arch_model
frame[\"ret\"] = frame[\"close\"].pct_change()
arch_model(frame[\"ret\"].dropna())
";
    assert_eq!(marked(rule, decimal).len(), 1);
    let rescaled = format!("{decimal}frame[\"ret\"] *= 100\n");
    assert_silent(rule, &rescaled);
    let filled = decimal.replace("dropna()", "fillna(2 * k)");
    assert_silent(rule, &filled);
}

#[test]
fn reads_of_a_rescaled_result_are_divided() {
    let source = "\
from arch import arch_model
res = arch_model(returns, rescale=True).fit(disp=\"off\")
variance = res.forecast(horizon=1).variance.iloc[-1, 0]
forecasts = res.forecast(horizon=2)
mean = forecasts.mean
volatility = res.conditional_volatility
";
    assert_eq!(
        fixed("rescaled-units", source),
        "\
from arch import arch_model
res = arch_model(returns, rescale=True).fit(disp=\"off\")
variance = (res.forecast(horizon=1).variance.iloc[-1, 0] / res.scale**2)
forecasts = res.forecast(horizon=2)
mean = (forecasts.mean / res.scale)
volatility = (res.conditional_volatility / res.scale)
"
    );
}

#[test]
fn rescaled_fix_keeps_reads_of_other_results() {
    let source = "\
from arch import arch_model
def one(y):
    am = arch_model(y, rescale=True)
    res = am.fit()
    return res.conditional_volatility
def two(y):
    res = arch_model(y).fit()
    return res.conditional_volatility
";
    let output = fixed("rescaled-units", source);
    assert_eq!(output.matches("/ res.scale)").count(), 1);
    assert!(output.ends_with("    return res.conditional_volatility\n"));
}

#[test]
fn rescale_needs_a_unit_read_and_no_scale_read() {
    let rule = "rescaled-units";
    let model = "from arch import arch_model\nres = arch_model(y, rescale=True).fit()\n";
    assert_silent(rule, model);
    assert_eq!(
        marked(rule, &format!("{model}f = other.forecast()\n")),
        ["rescale=True"]
    );
    assert_silent(rule, &format!("{model}f = res.forecast()\ns = res.scale\n"));
}

#[test]
fn compute_is_inserted_once_after_the_assignment() {
    let source = "\
from arch.bootstrap import MCS
def run(losses):
    mcs = MCS(losses, size=0.1, seed=0)  # bootstrap
    kept = mcs.included
    return kept, mcs.pvalues
";
    assert_eq!(
        fixed("results-before-compute", source),
        "\
from arch.bootstrap import MCS
def run(losses):
    mcs = MCS(losses, size=0.1, seed=0)  # bootstrap
    mcs.compute()
    kept = mcs.included
    return kept, mcs.pvalues
"
    );
}

#[test]
fn a_test_that_can_be_computed_elsewhere_is_left_alone() {
    let rule = "results-before-compute";
    let source = "\
import arch.bootstrap
import pytest
spa = arch.bootstrap.SPA(b, m)
spa.pvalues
";
    assert_eq!(marked(rule, source), ["spa.pvalues"]);
    for silent in [
        "helper(spa)\n",
        "alias = spa\n",
        "spa.compute()\n",
        "del spa\n",
    ] {
        assert_silent(rule, &format!("{source}{silent}"));
    }
    let expected = source.replace(
        "spa.pvalues",
        "with pytest.raises(RuntimeError):\n    spa.pvalues",
    );
    assert_silent(rule, &expected);
    let unrelated = source.replace(
        "import arch.bootstrap\n",
        "import arch\nimport other as arch\n",
    );
    assert_silent(rule, &unrelated);
}

#[test]
fn a_forecast_per_origin_moves_before_the_loop() {
    let source = "\
from arch import arch_model
rows = []
for origin in range(first, len(returns)):
    rows.append(res.forecast(horizon=10, start=origin).variance.iloc[0])
";
    assert_eq!(
        fixed("forecast-per-origin", source),
        "\
from arch import arch_model
rows = []
origin_forecasts = res.forecast(horizon=10, start=first)
for origin in range(first, len(returns)):
    rows.append(origin_forecasts.variance.iloc[origin - first])
"
    );
}

#[test]
fn a_comprehension_over_origins_keeps_its_rows() {
    let source = "\
import arch
def rows(res, n):
    return {i: res.forecast(start=i).mean.iloc[0, 1] for i in range(n)}
def late(res, n):
    return [res.forecast(start=i).mean.iloc[0] for i in range(n - 5, n)]
";
    assert_eq!(
        fixed("forecast-per-origin", source),
        "\
import arch
def rows(res, n):
    origin_forecasts = res.forecast(start=0)
    return {i: origin_forecasts.mean.iloc[i, 1] for i in range(n)}
def late(res, n):
    origin_forecasts = res.forecast(start=n - 5)
    return [origin_forecasts.mean.iloc[i - (n - 5)] for i in range(n - 5, n)]
"
    );
}

#[test]
fn a_forecast_that_depends_on_the_loop_has_no_fix() {
    let rule = "forecast-per-origin";
    for body in [
        // The row is not the first one, or is not read in place.
        "    rows.append(res.forecast(start=i).variance.iloc[-1])\n",
        "    rows.append(res.forecast(start=i))\n",
        // An argument changes in the loop.
        "    h = steps(i)\n    rows.append(res.forecast(horizon=h, start=i).variance.iloc[0])\n",
        // Two forecasts would compete for one variable.
        "    a = res.forecast(start=i).mean.iloc[0], other.forecast(horizon=2).mean\n",
    ] {
        let source = format!("import arch\nfor i in range(5, 9):\n{body}");
        assert_eq!(applicabilities(rule, &source), [None], "{body}");
    }
}

#[test]
fn loops_with_a_result_per_origin_are_left_alone() {
    let rule = "forecast-per-origin";
    for source in [
        "for i in range(9):\n    res = am.fit(last_obs=i)\n    res.forecast(start=i)\n",
        "for i in range(9):\n    fits[i].forecast(start=i)\n",
        "for i in range(9):\n    res.forecast(horizon=i, start=i)\n",
        "for i in (1, 5):\n    res.forecast(start=i)\n",
        "for i in range(9):\n    res.forecast(start=j)\n",
        "[am.fix(p).forecast(start=i) for i in range(9)]\n",
    ] {
        assert_silent(rule, &format!("import arch\n{source}"));
    }
}

#[test]
fn models_without_an_analytic_forecast_simulate() {
    let source = "\
from arch import arch_model
res = arch_model(returns, vol=\"EGARCH\", p=1, o=1, q=1).fit(disp=\"off\")
forecasts = res.forecast(horizon=5)
again = res.forecast(horizon=5, method=\"analytic\")
fig = res.hedgehog_plot()
";
    assert_eq!(
        fixed("analytic-forecast-horizon", source),
        "\
from arch import arch_model
res = arch_model(returns, vol=\"EGARCH\", p=1, o=1, q=1).fit(disp=\"off\")
forecasts = res.forecast(horizon=5, method=\"simulation\")
again = res.forecast(horizon=5, method=\"simulation\")
fig = res.hedgehog_plot(method=\"simulation\")
"
    );
}

#[test]
fn analytic_forecast_reads_vol_and_power() {
    let rule = "analytic-forecast-horizon";
    let count = |model: &str, call: &str| {
        let source = format!(
            "from arch import arch_model\nimport pytest\nam = arch_model(y{model})\nres = am.fix(p)\n{call}\n"
        );
        marked(rule, &source).len()
    };
    let forecast = "res.forecast(horizon=2)";
    assert_eq!(count(", vol='fiaparch'", forecast), 1);
    assert_eq!(count(", vol='FIGARCH', power=1", forecast), 1);
    assert_eq!(count(", power=1.5", forecast), 1);
    assert_eq!(count(", power=2.0", forecast), 0);
    assert_eq!(count(", vol='harch', power=1.0", forecast), 0);
    assert_eq!(count(", vol=vol, power=1.0", forecast), 0);
    assert_eq!(count(", vol='egarch', **options", forecast), 0);

    let egarch = ", vol='egarch'";
    assert_eq!(count(egarch, "res.forecast(horizon=1)"), 0);
    assert_eq!(count(egarch, "res.forecast(horizon=5, **options)"), 0);
    assert_eq!(count(egarch, "res.forecast()"), 0);
    assert_eq!(count(egarch, "res.hedgehog_plot(horizon=10)"), 1);
    assert_eq!(count(egarch, "res.hedgehog_plot(params)"), 0);
    assert_eq!(count(egarch, "res.hedgehog_plot(horizon=h)"), 0);
    assert_eq!(
        count(egarch, "am.volatility = GARCH()\nres.hedgehog_plot()"),
        0
    );
    let expected = "with pytest.raises(ValueError):\n    res.forecast(horizon=5)";
    assert_eq!(count(egarch, expected), 0);
}

#[test]
fn rejected_numbers_are_rewritten() {
    let source = "\
from arch import arch_model
from arch.bootstrap import IIDBootstrap
from arch.unitroot import ADF
test = ADF(prices, lags=5.0)
model = arch_model(returns, vol=\"ngarch\")
interval = IIDBootstrap(returns, seed=0).conf_int(np.mean, reps=1000, size=95)
";
    let output = fixed("arch-rejected-number", source);
    assert!(output.contains("ADF(prices, lags=5)\n"));
    assert!(output.contains("arch_model(returns, vol=\"ngarch\", o=1)\n"));
    assert!(output.contains(".conf_int(np.mean, reps=1000, size=0.95)\n"));
}

#[test]
fn each_counted_keyword_is_read_where_arch_checks_it() {
    let rule = "arch-rejected-number";
    let header = "\
from arch import arch_model
from arch.bootstrap import SPA
from arch.univariate import ARCH, ARX, FIGARCH, GARCH
from arch.unitroot import DFGLS, KPSS
import pytest
res = arch_model(y).fit()
";
    let check = |line: &str| applicabilities(rule, &format!("{header}{line}\n"));
    let unsafe_fix = [Some(Applicability::Unsafe)];
    let no_fix = [None];
    for line in [
        "FIGARCH(p=1.)",
        "ARX(y, lags=2.0)",
        "DFGLS(y, max_lags=1_0.0)",
        "arch_model(y, vol='aparch', o=01.0)",
        "SPA(b, m, reps=100.0)",
        "anything.apply(f, reps=10.0)",
        "res.hedgehog_plot(horizon=2.0)",
        "res.forecast(method='simulation', simulations=100.0)",
    ] {
        assert_eq!(check(line), unsafe_fix, "{line}");
    }
    for line in [
        "GARCH(q=1.5)",
        "KPSS(y, lags=1e1)",
        "SPA(b, m, reps=2.5)",
        "res.forecast(horizon=2.5)",
        "bs.conf_int(f, size=1)",
        "bs.conf_int(f, size=90.0)",
        "bs.conf_int(f, size=100)",
        "arch_model(y, vol='NGARCH', o=0)",
    ] {
        assert_eq!(check(line), no_fix, "{line}");
    }
    for line in [
        "ARCH(p=1, o=1.0)",
        "KPSS(y, max_lags=1.0)",
        "arch_model(y, vol='harch', p=1.0)",
        "arch_model(y, vol=vol, p=1.0)",
        "arch_model(y, p=1.0, **options)",
        "arch_model(y, x, 'ar', 1, 'arch', o=1.0)",
        "arch_model(y, vol='ngarch', o=order)",
        "arch_model(y, vol='ngarch', **options)",
        "other.forecast(horizon=2.0)",
        "bs.conf_int(f, size=0.95)",
        "bs.conf_int(f, size=0)",
        "with pytest.raises(TypeError):\n    GARCH(p=1.0)",
        "with pytest.raises(ValueError):\n    arch_model(y, vol='ngarch')",
    ] {
        assert_eq!(check(line), [], "{line}");
    }
    let source = format!("{header}arch_model(y, vol='aparch', o=01.0)\n");
    assert!(fixed(rule, &source).ends_with("arch_model(y, vol='aparch', o=1)\n"));
}

#[test]
fn unknown_options_are_reported_and_only_nc_is_fixed() {
    let source = "\
from arch import arch_model
from arch.unitroot import ADF
gjr = arch_model(returns, vol=\"gjr\", dist=\"student\")
res = gjr.fit(cov_type=\"mle\")
adf = ADF(prices, trend=\"nc\")
";
    let rule = "arch-unknown-option";
    assert_eq!(
        marked(rule, source),
        ["\"gjr\"", "\"student\"", "\"mle\"", "\"nc\""]
    );
    assert_eq!(
        fixed(rule, source),
        source.replace("trend=\"nc\"", "trend=\"n\"")
    );
}

#[test]
fn every_option_table_accepts_its_values_and_reports_others() {
    let rule = "arch-unknown-option";
    let header = "\
from arch import arch_model
from arch.bootstrap import MCS, SPA, IIDBootstrap, RealityCheck, StepM
from arch.unitroot import *
from arch.unitroot import ADF, DFGLS, KPSS, PhillipsPerron, VarianceRatio, ZivotAndrews
from arch.unitroot import auto_bandwidth
from arch.unitroot.cointegration import CanonicalCointegratingReg, DynamicOLS
from arch.unitroot.cointegration import FullyModifiedOLS, engle_granger, phillips_ouliaris
am = arch_model(y)
res = am.fit()
bs = IIDBootstrap(y)
"
    .replace("from arch.unitroot import *\n", "");
    // One call per variant of the spec, with a value that arch takes.
    for (call, accepted) in [
        ("arch_model(y, mean=$)", "HARX"),
        ("arch_model(y, vol=$)", "Constant"),
        ("arch_model(y, dist=$)", "generalized error"),
        ("ADF(y, trend=$)", "ctt"),
        ("engle_granger(y, x, trend=$)", "n"),
        ("phillips_ouliaris(y, x, trend=$)", "ct"),
        ("DynamicOLS(y, x, trend=$)", "c"),
        ("FullyModifiedOLS(y, x, trend=$)", "c"),
        ("CanonicalCointegratingReg(y, x, trend=$)", "c"),
        ("DFGLS(y, trend=$)", "ct"),
        ("KPSS(y, trend=$)", "c"),
        ("PhillipsPerron(y, trend=$)", "n"),
        ("VarianceRatio(y, trend=$)", "n"),
        ("ZivotAndrews(y, trend=$)", "t"),
        ("ADF(y, method=$)", "tstat"),
        ("engle_granger(y, x, method=$)", "MAIC"),
        ("DynamicOLS(y, x, method=$)", "hqic"),
        ("PhillipsPerron(y, test_type=$)", "rho"),
        ("phillips_ouliaris(y, x, test_type=$)", "Pz"),
        ("auto_bandwidth(y, kernel=$)", "andrews"),
        ("MCS(y, 0.1, method=$)", "R"),
        ("SPA(y, x, bootstrap=$)", "moving block"),
        ("StepM(y, x, bootstrap=$)", "moving_block"),
        ("RealityCheck(y, x, bootstrap=$)", "sb"),
        ("am.fit(cov_type=$)", "Robust"),
        ("am.fit(disp=$)", "final"),
        ("res.forecast(method=$)", "bootstrap"),
        ("am.forecast(p, align=$)", "horizon"),
        ("res.hedgehog_plot(plot_type=$)", "mean"),
        ("res.hedgehog_plot(method=$)", "simulation"),
        ("bs.conf_int(f, method=$)", "bias-corrected"),
        ("IIDBootstrap(y).conf_int(f, tail=$)", "two"),
    ] {
        let line = |value: &str| format!("{header}{}\n", call.replace('$', value));
        assert_silent(rule, &line(&format!("'{accepted}'")));
        assert_eq!(marked(rule, &line("'zzz'")), ["'zzz'"], "{call}");
        assert_silent(rule, &line("variable"));
    }
}

#[test]
fn nc_is_fixed_only_where_n_exists() {
    let rule = "arch-unknown-option";
    let source = "\
from arch.unitroot import KPSS, PhillipsPerron
KPSS(y, trend='nc')
PhillipsPerron(y, trend=r'NC')
";
    assert_eq!(
        applicabilities(rule, source),
        [None, Some(Applicability::Unsafe)]
    );
    assert!(fixed(rule, source).ends_with("PhillipsPerron(y, trend=r'n')\n"));
}

#[test]
fn options_of_other_objects_and_expected_errors_are_left_alone() {
    let source = "\
import pytest
from arch import arch_model
from other import ADF, MCS
ADF(y, trend='zzz')
MCS(y, method='zzz')
other.fit(cov_type='HC0')
other.conf_int(f, method='zzz')
arch_model(y, vol=f'{name}')
with pytest.raises(ValueError):
    arch_model(y, vol='zzz')
with self.assertWarns(UserWarning):
    arch_model(y, vol='zzz')
";
    assert_silent("arch-unknown-option", source);
}

#[test]
fn ignored_arguments_are_dropped() {
    // The spec rewrites by dropping the argument, where its example picks another model.
    let source = "\
from arch import arch_model
from arch.unitroot import ADF
ar = arch_model(returns, lags=2)
with_regressors = arch_model(returns, x=x, vol=\"garch\", p=1, q=1)
positional = arch_model(returns, x, vol=\"garch\")
arch3 = arch_model(returns, vol=\"arch\", q=3)
adf = ADF(prices, lags=4, method=\"bic\")
paths = res.forecast(horizon=5, method=\"simulation\", random_state=np.random.RandomState(0))
";
    assert_eq!(
        fixed("arch-ignored-argument", source),
        "\
from arch import arch_model
from arch.unitroot import ADF
ar = arch_model(returns)
with_regressors = arch_model(returns, vol=\"garch\", p=1, q=1)
positional = arch_model(returns, None, vol=\"garch\")
arch3 = arch_model(returns, vol=\"arch\")
adf = ADF(prices, lags=4)
paths = res.forecast(horizon=5, method=\"simulation\")
"
    );
}

#[test]
fn each_ignored_argument_needs_its_model() {
    let rule = "arch-ignored-argument";
    let header = "\
import pytest
from arch import arch_model
from arch.unitroot import ADF, DFGLS, KPSS
";
    let check = |line: &str| {
        let source = format!("{header}{line}\n");
        marked(rule, &source)
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        check("arch_model(y, vol='HARCH', o=1, q=2, power=1)"),
        ["o=1", "q=2", "power=1"]
    );
    assert_eq!(
        check("arch_model(y, vol='ngarch', o=1, power=1.0)"),
        ["power=1.0"]
    );
    assert_eq!(
        check("arch_model(y, vol='figarch', o=1, power=1.0)"),
        ["o=1"]
    );
    assert_eq!(
        check("arch_model(y, mean='LS', x=x, lags=[1, 5])"),
        ["lags=[1, 5]"]
    );
    assert_eq!(
        check("arch_model(y, mean='har', x=x, lags=[1, 5])"),
        ["x=x"]
    );
    assert_eq!(
        check("DFGLS(y, 4, method='aic', max_lags=9)"),
        ["method='aic'", "max_lags=9"]
    );
    assert_eq!(
        check("anything.forecast(method='BOOTSTRAP', rng=r)"),
        ["rng=r"]
    );
    assert_eq!(
        check("with pytest.raises(TypeError):\n    ADF(y, 4, method='aic', max_lags=2.5)"),
        ["method='aic'"]
    );
    for silent in [
        "arch_model(y, x, 'ar', lags=2)",
        "arch_model(y, lags=2, **options)",
        "arch_model(*args, lags=2)",
        "arch_model(y, None)",
        "arch_model(y, mean=mean, x=x, lags=2)",
        "arch_model(y, vol='arch', q=0, o=0, power=2)",
        "arch_model(y, vol=vol, power=1.0)",
        "ADF(y, lags=None, method='aic')",
        "ADF(y, lags=4, method=None)",
        "KPSS(y, lags=4, method='aic')",
        "res.forecast(method='simulation', random_state=None)",
        "res.forecast(method='simulation', random_state=s, rng=r)",
        "res.forecast(method='analytic', random_state=s)",
        "vol.forecast(p, r, b, v, method='simulation', random_state=s)",
    ] {
        assert_eq!(check(silent), [""; 0], "{silent}");
    }
}

#[test]
fn unseeded_constructors_get_a_seed() {
    let source = "\
import arch.bootstrap
from arch.bootstrap import StationaryBootstrap
bs = StationaryBootstrap(10, returns)
interval = bs.conf_int(np.mean, 1000)
spa = arch.bootstrap.SPA(
    benchmark,
    models,
)
";
    assert_eq!(
        fixed("arch-unseeded-draws", source),
        "\
import arch.bootstrap
from arch.bootstrap import StationaryBootstrap
bs = StationaryBootstrap(10, returns, seed=0)
interval = bs.conf_int(np.mean, 1000)
spa = arch.bootstrap.SPA(
    benchmark,
    models, seed=0
)
"
    );
}

#[test]
fn draws_that_have_a_seed_are_left_alone() {
    let rule = "arch-unseeded-draws";
    let header = "from arch import arch_model\nfrom arch.bootstrap import IIDBootstrap, MCS\n";
    for silent in [
        "IIDBootstrap(x, random_state=rs)",
        "IIDBootstrap(x, **options)",
        "bs = IIDBootstrap(x)\nbs.seed(1)",
        "self.bs = IIDBootstrap(x)\nself.bs.generator = g",
        "mcs = MCS(x, 0.1)\nmcs.state = s",
        "class Sub(make(IIDBootstrap(x))):\n    pass",
        "res.forecast(method='simulation', rng=r)",
        "res.forecast(method='bootstrap', random_state=r)",
        "res.forecast(method='bootstrap', **options)",
        "other.simulate(p, 100)",
        "arch_model(None).simulate(p, 100)\nd = Normal(seed=0)",
        "res.forecast(method='simulation')\nd = dists.StudentsT(seed=0)",
    ] {
        assert_silent(rule, &format!("{header}{silent}\n"));
    }
    // A seeded distribution does not seed a bootstrap forecast.
    let bootstrap = format!("{header}res.forecast(method='bootstrap')\nd = Normal(seed=0)\n");
    assert_eq!(applicabilities(rule, &bootstrap), [None]);
    let other_attribute = format!("{header}bs = IIDBootstrap(x)\nother.state = s\n");
    assert_eq!(marked(rule, &other_attribute), ["IIDBootstrap(x)"]);
}

#[test]
fn removed_forms_are_rewritten() {
    // The spec has no fix for `bs.seed(...)`, where its example moves the seed.
    let source = "\
from arch import arch_model
from arch.__future__ import reindexing
from arch.bootstrap import IIDBootstrap
from arch.univariate import Normal

bs = IIDBootstrap(x, random_state=np.random.RandomState(0))
bs.seed(1234)
dist = Normal(random_state=np.random.RandomState(0))
res = arch_model(y).fit()
fig = res.hedgehog_plot(type=\"mean\")
";
    let rule = "removed-in-arch";
    assert_eq!(
        fixed(rule, source),
        "\
from arch import arch_model
from arch.bootstrap import IIDBootstrap
from arch.univariate import Normal

bs = IIDBootstrap(x, seed=np.random.RandomState(0))
bs.seed(1234)
dist = Normal(seed=np.random.RandomState(0))
res = arch_model(y).fit()
fig = res.hedgehog_plot(plot_type=\"mean\")
"
    );
    assert_eq!(
        applicabilities(rule, source),
        [
            Some(Applicability::Unsafe),
            Some(Applicability::Unsafe),
            None,
            Some(Applicability::Unsafe),
            Some(Applicability::Unsafe),
        ]
    );
}

#[test]
fn bootstrap_state_methods_become_properties() {
    let source = "\
from arch.bootstrap import LocalBlockBootstrap
bs = LocalBlockBootstrap(5, 9, x)
state = bs.get_state()
bs.set_state(
    first
    or state
)
bs.random_state = rs
done = bs.set_state(state)
bs.get_state(True)
";
    let rule = "removed-in-arch";
    assert_eq!(
        fixed(rule, source),
        "\
from arch.bootstrap import LocalBlockBootstrap
bs = LocalBlockBootstrap(5, 9, x)
state = bs.state
bs.state = (first
    or state)
bs.generator = rs
done = bs.set_state(state)
bs.get_state(True)
"
    );
    assert_eq!(marked(rule, source).len(), 5);
}

#[test]
fn distributions_take_no_positional_argument() {
    let rule = "removed-in-arch";
    let source = "\
import arch.univariate
from arch.univariate.distribution import SkewStudent
from scipy.stats import Normal
a = SkewStudent((rs))
b = arch.univariate.StudentsT(rs, 1)
c = Normal(rs)
d = SkewStudent(*args)
";
    assert_eq!(
        applicabilities(rule, source),
        [Some(Applicability::Unsafe), None]
    );
    assert!(fixed(rule, source).contains("a = SkewStudent(seed=(rs))\n"));
}

#[test]
fn removed_imports_leave_valid_blocks() {
    let rule = "removed-in-arch";
    let source = "\
import os; import arch.__future__.reindexing
def only():
    from arch.__future__ import reindexing
    import arch.__future__
def mixed():
    import os, arch.__future__
def moved():
    from arch.utility import test, cov_nw as long_run
    from arch.utility import (cov_nw)
    from arch.utility import (
        test,  # runner
        cov_nw,
    )
    from arch.utility import test as cov_nw
";
    assert_eq!(
        fixed(rule, source),
        "\
import os; pass
def only():
    pass
    pass
def mixed():
    import os, arch.__future__
def moved():
    from arch.utility import test
    from arch.utility.cov import cov_nw as long_run
    from arch.utility.cov import (cov_nw)
    from arch.utility import (
        test,  # runner
        cov_nw,
    )
    from arch.utility import test as cov_nw
"
    );
    assert_eq!(marked(rule, source).len(), 7);
}

#[test]
fn read_only_attributes_and_the_nested_pair_have_no_fix() {
    let rule = "removed-in-arch";
    let source = "\
from arch.bootstrap import IIDBootstrap, MovingBlockBootstrap, StepM
bs = MovingBlockBootstrap(5, x)
bs.block_size = 9
test = StepM(b, m, nested=True, studentize=False)
test.bootstrap = bs
test.set_state(s)
StepM(b, m, nested=True, studentize=True)
iid = IIDBootstrap(x)
iid.block_size = 9
other.block_size = 9
rng.seed(1)
";
    assert_eq!(
        marked(rule, source),
        [
            "bs.block_size = 9",
            "nested=True",
            "test.bootstrap = bs",
            "test.set_state(s)",
        ]
    );
    assert_eq!(applicabilities(rule, source), [None; 4]);
}

#[test]
fn code_for_old_releases_is_left_alone() {
    let source = "\
import arch
import pytest
from arch.bootstrap import IIDBootstrap
bs = IIDBootstrap(x)
try:
    import arch.__future__.reindexing
except (KeyError, ModuleNotFoundError):
    pass
try:
    bs.seed(1)
except:
    pass
if arch.__version__ < \"8\":
    bs.get_state()
elif PARSED < parse_version(\"9\"):
    bs.random_state
with pytest.warns(FutureWarning):
    IIDBootstrap(x, random_state=rs)
";
    let rule = "removed-in-arch";
    assert_silent(rule, source);
    let unrelated = "\
from arch.bootstrap import IIDBootstrap
bs = IIDBootstrap(x)
try:
    bs.seed(1)
except KeyError:
    pass
";
    assert_eq!(marked(rule, unrelated), ["bs.seed(1)"]);
}
