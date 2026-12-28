//! Focused `linearmodels` cases: the spec examples and the variants that the golden samples do not
//! reach.

use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn rule_set(rule: &str) -> RuleSet {
    RuleSet::from_selectors(&[format!("linearmodels/{rule}")], &[])
        .expect("rule must be registered")
}

/// The message of each diagnostic, and whether it has a fix.
fn reports(rule: &str, source: &str) -> Vec<(String, bool)> {
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set(rule));
    assert!(result.syntax_error.is_none(), "invalid sample: {source}");
    result
        .diagnostics
        .into_iter()
        .map(|d| (d.message, d.fix.is_some()))
        .collect()
}

fn assert_silent(rule: &str, source: &str) {
    assert_eq!(reports(rule, source), [], "{source}");
}

/// Check that the rule reports `source` once, without a fix, and says `text`.
fn assert_unfixed(rule: &str, source: &str, text: &str) {
    let found = reports(rule, source);
    assert!(
        matches!(&*found, [(message, false)] if message.contains(text)),
        "{source}: {found:?}"
    );
}

/// Check one pass of every fix. The fixes must not run without `--unsafe-fixes`.
fn assert_fixed(rule: &str, source: &str, expected: &str) {
    let path = Path::new("sample.py");
    let rules = rule_set(rule);
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(apply_fixes(source, &result.diagnostics, false).1, 0);
    let (output, _) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(output, expected);
    let after = xpx::check_source(&output, path, &rules);
    assert!(after.syntax_error.is_none(), "invalid fix: {output}");
}

#[test]
fn absorbed_columns_are_cast_to_category() {
    let rule = "absorb-not-categorical";
    assert_fixed(
        rule,
        "\
from linearmodels.iv import AbsorbingLS
model = AbsorbingLS(data.y, data[[\"x\"]], absorb=data[[\"firm\"]])
",
        "\
from linearmodels.iv import AbsorbingLS
model = AbsorbingLS(data.y, data[[\"x\"]], absorb=data[[\"firm\"]].astype(\"category\"))
",
    );
    assert_unfixed(
        rule,
        "from linearmodels.iv import AbsorbingLS\nAbsorbingLS(y, x, absorb=a if b else c)\n",
        "or pass a if b else c.astype(\"category\")",
    );
    for silent in [
        "AbsorbingLS(y, x, absorb=None)",
        "AbsorbingLS(y, x)",
        "AbsorbingLS(y, x, absorb=pd.cut(firm, 3))",
        "AbsorbingLS(y, x, absorb=pd.Categorical(firm))",
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels.iv import AbsorbingLS\n{silent}\n"),
        );
    }
    // `shortcut(` is not `cut(`, and another library's class is not reported.
    let shortcut =
        "from linearmodels.iv import AbsorbingLS\nAbsorbingLS(y, x, absorb=shortcut(firm))\n";
    assert_eq!(reports(rule, shortcut).len(), 1);
    assert_silent(
        rule,
        "import linearmodels\nfrom mine import AbsorbingLS\nAbsorbingLS(y, x, absorb=firm)\n",
    );
}

#[test]
fn clustered_fit_gets_groups_on_panel_models_only() {
    let rule = "clustered-without-clusters";
    assert_fixed(
        rule,
        "\
from linearmodels import PanelOLS
result = PanelOLS(y, X, entity_effects=True).fit(cov_type=\"clustered\")
other = PanelOLS.from_formula(\"y ~ 1 + x\", data).fit(
    cov_type=\"One-Way\",  # clustered
)
",
        "\
from linearmodels import PanelOLS
result = PanelOLS(y, X, entity_effects=True).fit(cov_type=\"clustered\", cluster_entity=True)
other = PanelOLS.from_formula(\"y ~ 1 + x\", data).fit(
    cov_type=\"One-Way\", cluster_entity=True  # clustered
)
",
    );
    let import = "from linearmodels import IV2SLS, IVGMM, PanelOLS";
    assert_unfixed(
        rule,
        &format!("{import}\nIV2SLS(a, b, c, d).fit(cov_type=\"clustered\")\n"),
        "For linearmodels OLS, IV2SLS",
    );
    let raises = "IVGMM(a, b, c, d).fit(cov_type=\"clustered\")";
    assert_unfixed(
        rule,
        &format!("{import}\n{raises}\n"),
        "fit raises TypeError",
    );
    for silent in [
        &format!("with pytest.raises(TypeError):\n    {raises}"),
        &format!("try:\n    {raises}\nexcept TypeError:\n    pass"),
        &format!("if hasattr(lm, \"IVGMM\"):\n    {raises}"),
        &format!("r = {raises} if hasattr(lm, \"x\") else None"),
        "PanelOLS(y, X).fit(cov_type=\"clustered\", clusters=c)",
        "PanelOLS(y, X).fit(cov_type=\"clustered\", **options)",
        "PanelOLS(y, X).fit(cov_type=\"robust\")",
        "m = PanelOLS(y, X)\nm = other(y, X)\nm.fit(cov_type=\"clustered\")",
        "m = PanelOLS(y, X)\nf = lambda m: m.fit(cov_type=\"clustered\")",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn covariance_options_get_their_cov_type() {
    let rule = "cov-option-without-cov-type";
    assert_fixed(
        rule,
        "\
from linearmodels import FamaMacBeth, LinearFactorModel, PanelOLS
result = PanelOLS(y, X, entity_effects=True).fit(cluster_entity=True)
fama = FamaMacBeth(y, X).fit(bandwidth=3)
panel = PanelOLS(y, X).fit(kernel=\"parzen\")
factor = LinearFactorModel(p, f).fit(bandwidth=3)
",
        "\
from linearmodels import FamaMacBeth, LinearFactorModel, PanelOLS
result = PanelOLS(y, X, entity_effects=True).fit(cluster_entity=True, cov_type=\"clustered\")
fama = FamaMacBeth(y, X).fit(bandwidth=3, cov_type=\"kernel\")
panel = PanelOLS(y, X).fit(kernel=\"parzen\", cov_type=\"kernel\")
factor = LinearFactorModel(p, f).fit(bandwidth=3, cov_type=\"kernel\")
",
    );
}

#[test]
fn covariance_options_with_another_cov_type_have_no_fix() {
    let rule = "cov-option-without-cov-type";
    let import = "from linearmodels import FamaMacBeth, PanelOLS, TradedFactorModel";
    for (call, text) in [
        (
            "PanelOLS(y, X).fit(cov_type=\"kernel\", cluster_time=True)",
            "cluster_time belongs to cov_type=\"clustered\"",
        ),
        (
            "PanelOLS(y, X).fit(cov_type=\"robust\", bandwidth=3)",
            "bandwidth belongs to cov_type=\"kernel\", and this fit call",
        ),
        (
            "FamaMacBeth(y, X).fit(cov_type=\"robust\", kernel=\"parzen\")",
            "FamaMacBeth reads kernel only",
        ),
        (
            "TradedFactorModel(p, f).fit(cov_type=\"robust\", bandwidth=3)",
            "bandwidth belongs to cov_type=\"kernel\" on a factor model",
        ),
    ] {
        assert_unfixed(rule, &format!("{import}\n{call}\n"), text);
    }
    // One `cov_type` cannot serve both options, so neither report has a fix.
    let both = format!("{import}\nPanelOLS(y, X).fit(cluster_entity=True, bandwidth=3)\n");
    let found = reports(rule, &both);
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|(_, has_fix)| !has_fix));
    for silent in [
        "FamaMacBeth(y, X).fit(\"kernel\", bandwidth=3)",
        "TradedFactorModel(p, f).fit(cov_type=\"unadjusted\", bandwidth=3)",
        "PanelOLS(y, X).fit(cov_type=name, bandwidth=3)",
        "PanelOLS(y, X).fit(bandwidth=3, **options)",
        "with self.assertRaises(ValueError):\n    PanelOLS(y, X).fit(bandwidth=3)",
        "with pytest.raises(ValueError):\n    TradedFactorModel(p, f).fit(bandwidth=3)",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn deprecated_import_and_options_are_replaced() {
    let rule = "deprecated-in-linearmodels";
    assert_fixed(
        rule,
        "\
from linearmodels.__future__ import ordering
from linearmodels.iv import AbsorbingLS

model = AbsorbingLS(y, x)
one = model.fit(lsmr_options={\"atol\": 1e-10}, debiased=True)
two = model.fit(lsmr_options=options)
",
        "\
from linearmodels.iv import AbsorbingLS

model = AbsorbingLS(y, x)
one = model.fit(absorb_options={\"atol\": 1e-10}, debiased=True, method=\"lsmr\")
two = model.fit(absorb_options=options, method=\"lsmr\")
",
    );
    for call in [
        "method=\"lsmr\", lsmr_options=o",
        "lsmr_options=o, **options",
    ] {
        assert_unfixed(
            rule,
            &format!("from linearmodels.iv import AbsorbingLS\nAbsorbingLS(y, x).fit({call})\n"),
            "lsmr_options of AbsorbingLS.fit is deprecated",
        );
    }
}

#[test]
fn deprecated_import_leaves_a_valid_block_and_bound_names() {
    let rule = "deprecated-in-linearmodels";
    assert_fixed(
        rule,
        "\
import linearmodels
if old:
    import linearmodels.__future__.ordering
def f():
    from linearmodels.__future__ import ordering
    return linearmodels.OLS
import linearmodels.__future__.ordering; x = 1
",
        "\
import linearmodels
if old:
    pass
def f():
    return linearmodels.OLS
pass; x = 1
",
    );
    assert_unfixed(
        rule,
        "import linearmodels.__future__.ordering\nlinearmodels.OLS(y, x)\n",
        "Delete the import.",
    );
}

#[test]
fn drop_missing_is_reported_where_it_is_read() {
    let rule = "deprecated-in-linearmodels";
    for source in [
        "from linearmodels import OLS, DROP_MISSING\nprint(DROP_MISSING)\n",
        "import linearmodels as lm\nlm.DROP_MISSING = True\n",
        "import linearmodels.iv\nprint(linearmodels.DROP_MISSING)\n",
    ] {
        assert_unfixed(rule, source, "linearmodels.DROP_MISSING has no effect");
    }
    assert_silent(rule, "import linearmodels\nprint(settings.DROP_MISSING)\n");
}

#[test]
fn effects_keywords_become_formula_terms() {
    let rule = "effects-keyword-with-formula";
    assert_fixed(
        rule,
        "\
from linearmodels import PanelOLS
model = PanelOLS.from_formula(\"lwage ~ 1 + exper\", data, entity_effects=True)
model = PanelOLS.from_formula('''lwage ~ 1 + exper''', time_effects=True, data=data)
",
        "\
from linearmodels import PanelOLS
model = PanelOLS.from_formula(\"lwage ~ 1 + exper + EntityEffects\", data)
model = PanelOLS.from_formula('''lwage ~ 1 + exper + TimeEffects''', data=data)
",
    );
    for arguments in [
        "f\"{y} ~ 1 + x\", data, entity_effects=True",
        "\"y ~ 1 + x\", data, entity_effects=False",
        "\"y ~ 1 + x + FixedEffects\", data, entity_effects=True",
        "formula=\"y ~ 1 + x\", data=data, entity_effects=True",
        "\"y ~ 1 + x\", data, entity_effects=True, time_effects=True",
    ] {
        assert_unfixed(
            rule,
            &format!("from linearmodels import PanelOLS\nPanelOLS.from_formula({arguments})\n"),
            "has no entity_effects argument and raises TypeError. The formula holds the effects",
        );
    }
    assert_silent(
        rule,
        "from linearmodels import PanelOLS\nPanelOLS(y, x, entity_effects=True)\n",
    );
}

#[test]
fn effects_outside_panel_ols_move_to_panel_ols() {
    let rule = "effects-outside-panel-ols";
    assert_fixed(
        rule,
        "\
from linearmodels import RandomEffects
model = RandomEffects.from_formula(\"lwage ~ 1 + hours + EntityEffects\", data)
",
        "\
from linearmodels import RandomEffects, PanelOLS
model = PanelOLS.from_formula(\"lwage ~ 1 + hours + EntityEffects\", data)
",
    );
    assert_fixed(
        rule,
        "\
import linearmodels.panel as lmp
from linearmodels.panel import PanelOLS, PooledOLS
model = lmp.PooledOLS.from_formula(formula=\"y ~ x + TimeEffects\", data=data)
model = PooledOLS.from_formula(\"y ~ x + TimeEffects\", data)
",
        "\
import linearmodels.panel as lmp
from linearmodels.panel import PanelOLS, PooledOLS
model = lmp.PanelOLS.from_formula(formula=\"y ~ x + TimeEffects\", data=data)
model = PanelOLS.from_formula(\"y ~ x + TimeEffects\", data)
",
    );
    assert_unfixed(
        rule,
        "\
from linearmodels import PooledOLS
from mine import PanelOLS
PooledOLS.from_formula(\"y ~ x + TimeEffects\", data)
",
        "drops the term in \"y ~ x + TimeEffects\"",
    );
    assert_silent(
        rule,
        "from linearmodels import PooledOLS\nPooledOLS.from_formula(\"y ~ x + MyTimeEffects\", data)\n",
    );
}

#[test]
fn first_difference_loses_its_constant() {
    let rule = "first-difference-constant";
    let import = "from linearmodels import FirstDifferenceOLS";
    for (before, after) in [
        (
            ".from_formula(\"lwage ~ 1 + hours\", data)",
            ".from_formula(\"lwage ~ hours\", data)",
        ),
        (
            ".from_formula(formula='y ~ x + 1', data=data)",
            ".from_formula(formula='y ~ x', data=data)",
        ),
        (
            ".from_formula(\"y ~ x + 1 + z + 10\", data)",
            ".from_formula(\"y ~ x + z + 10\", data)",
        ),
        ("(y, sm.add_constant(X))", "(y, X)"),
        (
            "(y, exog=add_constant(a if b else c, prepend=False))",
            "(y, exog=a if b else c)",
        ),
    ] {
        assert_fixed(
            rule,
            &format!("{import}\nFirstDifferenceOLS{before}\n"),
            &format!("{import}\nFirstDifferenceOLS{after}\n"),
        );
    }
    for (call, text) in [
        (".from_formula(\"y ~ 1\", data)", "\"y ~ 1\" has a 1 term"),
        (
            "(y, sm.add_constant(data=X))",
            "add_constant gives exog one",
        ),
    ] {
        assert_unfixed(rule, &format!("{import}\nFirstDifferenceOLS{call}\n"), text);
    }
    for silent in [
        "FirstDifferenceOLS.from_formula(\"y ~ x + 10\", data)",
        "FirstDifferenceOLS.from_formula(f\"y ~ 1 + {x}\", data)",
        "FirstDifferenceOLS(sm.add_constant(y), X)",
        "with pytest.raises(ValueError):\n    FirstDifferenceOLS(y, sm.add_constant(X))",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn powers_of_values_are_wrapped() {
    let rule = "formula-power-term";
    assert_fixed(
        rule,
        "\
from linearmodels import IV2SLS, SUR
model = IV2SLS.from_formula(\"lwage ~ 1 + exper + exper**2\", data)
model = IV2SLS.from_formula(\"y ~ a ** 2 + b**3+c + [d ~ e**2]\", data)
model = SUR.from_formula({\"one\": \"y ~ 1 + x**2\", \"two\": \"z ~ 1 + x\"}, data)
",
        "\
from linearmodels import IV2SLS, SUR
model = IV2SLS.from_formula(\"lwage ~ 1 + exper + I(exper**2)\", data)
model = IV2SLS.from_formula(\"y ~ I(a ** 2) + I(b**3)+c + [d ~ I(e**2)]\", data)
model = SUR.from_formula({\"one\": \"y ~ 1 + I(x**2)\", \"two\": \"z ~ 1 + x\"}, data)
",
    );
    for formula in [
        "y ~ 1 + (a + b)**2",
        "y ~ I(a**2)",
        "y ~ a**b",
        "y ~ a**2:b",
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels import IV2SLS\nIV2SLS.from_formula(\"{formula}\", data)\n"),
        );
    }
}

#[test]
fn formulas_get_a_constant() {
    let rule = "formula-without-constant";
    assert_fixed(
        rule,
        "\
from linearmodels import IV2SLS, SUR, PooledOLS
model = PooledOLS.from_formula(\"lwage ~ exper\", data)
iv = IV2SLS.from_formula(\"lwage ~ exper + [educ ~ fatheduc + motheduc]\", data)
system = SUR.from_formula({\"one\": \"y~x\", \"two\": \"z ~ x\"}, data)
",
        "\
from linearmodels import IV2SLS, SUR, PooledOLS
model = PooledOLS.from_formula(\"lwage ~ 1 + exper\", data)
iv = IV2SLS.from_formula(\"lwage ~ 1 + exper + [educ ~ fatheduc + motheduc]\", data)
system = SUR.from_formula({\"one\": \"y~ 1 + x\", \"two\": \"z ~ 1 + x\"}, data)
",
    );
    for formula in [
        "y ~ x + 1",
        "y ~ 0 + x",
        "y ~ x -1",
        "y ~ const + x",
        "y ~ C(z) + x",
        "y ~ x + EntityEffects",
    ] {
        assert_silent(
            rule,
            &format!(
                "from linearmodels import PanelOLS\nPanelOLS.from_formula(\"{formula}\", data)\n"
            ),
        );
    }
    for silent in [
        "PanelOLS.from_formula(\"y ~ x\", data, other_effects=z)",
        "IV2SLS.from_formula(\"y ~ x\", data)",
        "FirstDifferenceOLS.from_formula(\"y ~ x\", data)",
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels import IV2SLS, FirstDifferenceOLS, PanelOLS\n{silent}\n"),
        );
    }
}

#[test]
fn compare_precision_gets_a_known_name() {
    let rule = "invalid-compare-precision";
    assert_fixed(
        rule,
        "\
from linearmodels.panel import compare
table = compare({\"pooled\": pooled, \"fixed\": fixed}, precision=\"se\")
table = compare(results, precision='T-Stats')
table = compare(results, precision=\"pvalue\")
",
        "\
from linearmodels.panel import compare
table = compare({\"pooled\": pooled, \"fixed\": fixed}, precision=\"std_errors\")
table = compare(results, precision='tstats')
table = compare(results, precision=\"pvalues\")
",
    );
    let import = "from linearmodels.iv import compare";
    assert_unfixed(
        rule,
        &format!("{import}\ncompare(results, precision=\"ci\")\n"),
        "Write precision=\"std_errors\" for standard errors under the coefficients.",
    );
    for silent in [
        "compare(results, precision=\"Std-Errors\")",
        "compare(results, precision=choice)",
        "other.compare(results, precision=\"se\")",
        "try:\n    compare(results, precision=\"se\")\nexcept ValueError:\n    pass",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn swapped_roles_change_places() {
    let rule = "iv-arguments-swapped";
    let import = "from linearmodels import IV2SLS";
    assert_fixed(
        rule,
        &format!("{import}\nmodel = IV2SLS(dependent, endog, exog, instruments)\n"),
        &format!("{import}\nmodel = IV2SLS(dependent, exog, endog, instruments)\n"),
    );
    assert_fixed(
        rule,
        &format!("{import}\nIV2SLS(y, df[ENDOG], self.exog, z, weights=w)\n"),
        &format!("{import}\nIV2SLS(y, self.exog, df[ENDOG], z, weights=w)\n"),
    );
    let source = format!("{import}\nIV2SLS(y, endog, exog, z)\n");
    assert!(
        reports(rule, &source)[0]
            .0
            .ends_with("Write IV2SLS(y, exog, endog, ...).")
    );
    for silent in [
        "IV2SLS(y, exog, endog, z)",
        "IV2SLS(y, endog_exog, exog, z)",
        "IV2SLS(y, get(endog), exog, z)",
        "IV2SLS(*parts, endog, exog)",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn instrument_models_need_four_arguments() {
    let rule = "iv-missing-arguments";
    let import = "from linearmodels import IV2SLS";
    for call in ["IV2SLS(y, X, Z)", "IV2SLS(y, X)", "IV2SLS(y, X, weights=w)"] {
        assert_unfixed(
            rule,
            &format!("{import}\n{call}\n"),
            "IV2SLS of linearmodels takes dependent, exog, endog and instruments",
        );
    }
    assert_fixed(
        rule,
        &format!("{import}\nIV2SLS(y, X, x, instrument=Z)\n"),
        &format!("{import}\nIV2SLS(y, X, x, instruments=Z)\n"),
    );
    assert_unfixed(
        rule,
        &format!("{import}\nIV2SLS(y, X, x, instrument=Z, instruments=Z)\n"),
        "has no instrument argument",
    );
    for silent in [
        "IV2SLS(y)",
        "IV2SLS(y, X, instruments=Z)",
        "IV2SLS(y, *parts)",
        "IV2SLS(y, X, None, None)",
        "with pytest.raises(TypeError):\n    IV2SLS(y, X, Z)",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
    assert_silent(
        rule,
        "import linearmodels\nfrom statsmodels.sandbox.regression.gmm import IV2SLS\nIV2SLS(y, X, Z)\n",
    );
}

#[test]
fn missing_exog_becomes_a_column_of_ones() {
    let rule = "iv-without-exog";
    assert_fixed(
        rule,
        "from linearmodels import IV2SLS\nmodel = IV2SLS(data.y, None, x, z)\n",
        "from linearmodels import IV2SLS\nimport numpy as np\nmodel = IV2SLS(data.y, np.ones((len(data.y), 1)), x, z)\n",
    );
    assert_unfixed(
        rule,
        "from linearmodels import IV2SLS\nnp = 1\nIV2SLS(y, None, x, z)\n",
        "exog is None here",
    );
    for silent in [
        "IV2SLS(y, None, None, None)",
        "IV2SLS(y, None, endog=x, instruments=z)",
        "IV2SLS(y, None, *parts)",
        "IV2SLS(y, X, x, z)",
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels import IV2SLS\n{silent}\n"),
        );
    }
}

#[test]
fn kernels_get_a_bandwidth() {
    let rule = "kernel-default-bandwidth";
    assert_fixed(
        rule,
        "\
from linearmodels import IVGMM
result = IVGMM(y, exog, endog, instruments, weight_type=\"kernel\").fit()
result = IVGMM(y, exog, endog, instruments).fit(cov_type=\"kernel\")
",
        "\
from linearmodels import IVGMM
result = IVGMM(y, exog, endog, instruments, weight_type=\"kernel\", optimal_bw=True).fit()
result = IVGMM(y, exog, endog, instruments).fit(cov_type=\"kernel\", optimal_bw=True)
",
    );
    for silent in [
        "IVGMM(a, b, c, d, weight_type=\"kernel\", bandwidth=4)",
        "IVGMM(a, b, c, d, weight_type=\"kernel\", **options)",
        "IVGMM(a, b, c, d, weight_type=\"robust\")",
        "IVSystemGMM(equations).fit(cov_type=\"kernel\")",
        "IV2SLS(a, b, c, d).fit(cov_type=\"kernel\")",
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels import IV2SLS, IVGMM, IVSystemGMM\n{silent}\n"),
        );
    }
}

#[test]
fn fitted_values_as_a_regressor_are_two_stages() {
    let rule = "manual-two-stage";
    let import = "from linearmodels import IV2SLS, IVGMM, OLS";
    for call in [
        "OLS(data.lwage, pd.concat([data[[\"const\"]], first.fitted_values], axis=1)).fit()",
        "OLS(y, first.fitted_values)",
        "OLS(y, exog=first.fitted_values)",
        "IVGMM(y, first.fitted_values.assign(c=1), endog=None, instruments=None)",
    ] {
        assert_unfixed(
            rule,
            &format!("{import}\n{call}\n"),
            "two stage least squares by hand",
        );
    }
    for silent in [
        "OLS(first.fitted_values, X)",
        "IV2SLS(y, first.fitted_values, x, z)",
        "sm.OLS(y, first.fitted_values)",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn panel_fits_are_clustered_by_entity() {
    let rule = "panel-default-covariance";
    assert_fixed(
        rule,
        "\
from linearmodels import PanelOLS, RandomEffects
result = PanelOLS(y, X, entity_effects=True).fit()
model = RandomEffects(y, X)
other = model.fit(debiased=True)
formula = RandomEffects.from_formula(\"y ~ 1 + x\", data).fit(debiased=True,)
",
        "\
from linearmodels import PanelOLS, RandomEffects
result = PanelOLS(y, X, entity_effects=True).fit(cov_type=\"clustered\", cluster_entity=True)
model = RandomEffects(y, X)
other = model.fit(debiased=True, cov_type=\"clustered\", cluster_entity=True)
formula = RandomEffects.from_formula(\"y ~ 1 + x\", data).fit(debiased=True, cov_type=\"clustered\", cluster_entity=True)
",
    );
    let import = "from linearmodels import BetweenOLS, FamaMacBeth, IV2SLS, PooledOLS";
    // Another option already says how to cluster, belongs to another covariance, or has a comment.
    for arguments in [
        "cluster_entity=True",
        "cluster_time=True",
        "clusters=groups",
        "bandwidth=3",
        "debiased=True,  # small sample\n",
    ] {
        assert_unfixed(
            rule,
            &format!("{import}\nPooledOLS(y, X).fit({arguments})\n"),
            "default to unadjusted covariance",
        );
    }
    for silent in [
        "PooledOLS(y, X).fit(cov_type=\"unadjusted\")",
        "PooledOLS(y, X).fit(cov_type=name)",
        "PooledOLS(y, X).fit(**options)",
        "PooledOLS(y, X).fit(*options)",
        "BetweenOLS(y, X).fit()",
        "FamaMacBeth(y, X).fit()",
        "IV2SLS(a, b, c, d).fit()",
        "sm.OLS(y, X).fit()",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn panel_ols_gets_entity_effects() {
    let rule = "panel-ols-without-effects";
    assert_fixed(
        rule,
        "\
import linearmodels as lm
from linearmodels import PanelOLS
fixed = PanelOLS(y, X).fit()
weighted = lm.PanelOLS(y, X, weights=w).fit()
formula = PanelOLS.from_formula('lwage ~ 1 + exper', data)
named = PanelOLS.from_formula(data=data, formula=\"\"\"y ~ x\"\"\")
",
        "\
import linearmodels as lm
from linearmodels import PanelOLS
fixed = PanelOLS(y, X, entity_effects=True).fit()
weighted = lm.PanelOLS(y, X, weights=w, entity_effects=True).fit()
formula = PanelOLS.from_formula('lwage ~ 1 + exper + EntityEffects', data)
named = PanelOLS.from_formula(data=data, formula=\"\"\"y ~ x + EntityEffects\"\"\")
",
    );
    let import = "from linearmodels import PanelOLS, PooledOLS";
    // `effects-keyword-with-formula` moves the effect of the keyword into the formula.
    assert_unfixed(
        rule,
        &format!("{import}\nPanelOLS.from_formula(\"y ~ x\", data, time_effects=True)\n"),
        "In linearmodels, \"y ~ x\" has no EntityEffects or TimeEffects term",
    );
    for silent in [
        "PanelOLS(y, X, entity_effects=False)",
        "PanelOLS(y, X, time_effects=True)",
        "PanelOLS(y, X, other_effects=z)",
        "PanelOLS(y, X, **options)",
        "PanelOLS(*parts)",
        "PooledOLS(y, X)",
        "PanelOLS.from_formula(\"y ~ x + TimeEffects\", data)",
        "PanelOLS.from_formula(\"y ~ x + FixedEffects\", data)",
        "PanelOLS.from_formula(\"y ~ x + C(firm)\", data)",
        "PanelOLS.from_formula(\"y ~ x\", data, other_effects=z)",
        "PanelOLS.from_formula(\"y ~ x\", data, **options)",
        "PanelOLS.from_formula(f\"y ~ {x}\", data)",
        "PanelOLS.from_formula(formula, data)",
        "PooledOLS.from_formula(\"y ~ x\", data)",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
    // `ABC(` is not the categorical term `C(`.
    let other = format!("{import}\nPanelOLS.from_formula(\"y ~ ABC(x)\", data)\n");
    assert_eq!(reports(rule, &other).len(), 1);
}

#[test]
fn removed_forms_are_reported() {
    let rule = "removed-in-linearmodels";
    assert_fixed(
        rule,
        "\
from linearmodels.iv import IV2SLS
result = IV2SLS(a, b, c, d).fit()
test = result.test_linear_constraint(restriction, value)
",
        "\
from linearmodels.iv import IV2SLS
result = IV2SLS(a, b, c, d).fit()
test = result.wald_test(restriction, value)
",
    );
    for import in [
        "from linearmodels.utility import MissingValueWarning, WaldTestStatistic",
        "import linearmodels.utility",
        "import os, linearmodels.utility as utility",
    ] {
        assert_unfixed(
            rule,
            &format!("{import}\n"),
            "linearmodels.utility was removed in linearmodels 4.18",
        );
    }
    for silent in [
        "from linearmodels.shared.utility import AttrDict",
        "import linearmodels.utility_functions",
        "from linearmodels import OLS\nfrom .linearmodels.utility import AttrDict",
        "try:\n    from linearmodels.utility import AttrDict\nexcept ImportError:\n    pass",
        "from linearmodels import OLS\nwith pytest.raises(AttributeError):\n    OLS(y, X).fit().test_linear_constraint",
        "from linearmodels import PanelOLS\nPanelOLS(y, X).fit().test_linear_constraint(r, v)",
        "import linearmodels\nresult.test_linear_constraint(r, v)",
        "from linearmodels import OLS\nfrom statsmodels.api import OLS\nOLS(y, X).fit().test_linear_constraint(r, v)",
    ] {
        assert_silent(rule, &format!("{silent}\n"));
    }
}

#[test]
fn statsmodels_result_names_are_translated() {
    let rule = "statsmodels-result-name";
    assert_fixed(
        rule,
        "\
from linearmodels import SUR, PanelOLS, TradedFactorModel
result = PanelOLS(y, X, entity_effects=True).fit()
print(result.summary())
errors = result.bse, result.tvalues, result.resid, result.fittedvalues
others = result.ssr, result.mse_resid, result.fvalue, result.f_pvalue
system = SUR(equations).fit()
print(system.summary(), system.resid)
print(TradedFactorModel(p, f).fit().tvalues)
",
        "\
from linearmodels import SUR, PanelOLS, TradedFactorModel
result = PanelOLS(y, X, entity_effects=True).fit()
print(result.summary)
errors = result.std_errors, result.tstats, result.resids, result.fitted_values
others = result.resid_ss, result.s2, result.f_statistic.stat, result.f_statistic.pval
system = SUR(equations).fit()
print(system.summary, system.resids)
print(TradedFactorModel(p, f).fit().tstats)
",
    );
}

#[test]
fn statsmodels_result_names_without_an_equal_have_no_fix() {
    let rule = "statsmodels-result-name";
    let import = "from linearmodels import OLS, SUR, LinearFactorModel";
    for (read, text) in [
        ("OLS(y, X).fit().aic", "There is no aic or bic."),
        (
            "OLS(y, X).fit().cov_params()",
            "Read cov for the covariance matrix.",
        ),
        (
            "OLS(y, X).fit().summary(  # table\n)",
            "summary is a property",
        ),
        (
            "SUR(equations).fit().ssr",
            "expose neither s2 nor f_statistic",
        ),
        (
            "LinearFactorModel(p, f).fit().fvalue",
            "expose neither s2 nor f_statistic",
        ),
        // The variable holds the results of two kinds of model.
        (
            "r = OLS(y, X).fit()\nr = SUR(e).fit()\nr.ssr",
            "expose neither s2 nor f_statistic",
        ),
    ] {
        assert_unfixed(rule, &format!("{import}\n{read}\n"), text);
    }
    let source = format!("{import}\nresult = OLS(y, X).fit()\nresult.summary()\n");
    assert!(
        reports(rule, &source)[0]
            .0
            .ends_with("Write result.summary, as in print(result.summary).")
    );
    for silent in [
        "OLS(y, X).fit().summary",
        "OLS(y, X).fit().summary(1)",
        "OLS(y, X).fit().summary.as_text()",
        "OLS(y, X).fit().std_errors",
        "OLS(y, X).bse",
        "LinearFactorModel(p, f).fit().resid",
        "LinearFactorModel(p, f).fit().fittedvalues",
        "sm.OLS(y, X).fit().summary()",
        "def f(result):\n    return result.bse",
        "r = OLS(y, X).fit()\nt = r.tvalues if hasattr(r, \"tvalues\") else r.tstats",
        "r = OLS(y, X).fit()\nr = sm.OLS(y, X).fit()\nr.bse",
        "for r in (OLS(y, X).fit(),):\n    r.bse",
        "with pytest.raises(AttributeError):\n    OLS(y, X).fit().bse",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn entity_goes_before_time_in_a_panel_index() {
    let rule = "time-before-entity-index";
    assert_fixed(
        rule,
        "\
from linearmodels import PanelOLS, PooledOLS
data = wage.set_index([\"year\", \"nr\"])
model = PanelOLS(data.lwage, data[[\"hours\", \"married\"]], entity_effects=True)
direct = PooledOLS.from_formula(\"y ~ 1 + x\", raw.set_index(['Date', 'firm'], drop=False).sort_index())
def fit(frame):
    frame.set_index([\"t\", \"id\"], inplace=True)
    return PooledOLS(frame.y, frame.x)
",
        "\
from linearmodels import PanelOLS, PooledOLS
data = wage.set_index([\"nr\", \"year\"])
model = PanelOLS(data.lwage, data[[\"hours\", \"married\"]], entity_effects=True)
direct = PooledOLS.from_formula(\"y ~ 1 + x\", raw.set_index(['firm', 'Date'], drop=False).sort_index())
def fit(frame):
    frame.set_index([\"id\", \"t\"], inplace=True)
    return PooledOLS(frame.y, frame.x)
",
    );
    let import = "from linearmodels import PanelOLS";
    let model = "PanelOLS(d.y, d.x)";
    assert_unfixed(
        rule,
        &format!(
            "{import}\nd = raw.set_index([\n    \"year\",  # time\n    \"nr\",\n])\n{model}\n"
        ),
        "Put the entity first, as in [\"nr\", \"year\"].",
    );
    // A merge before the index is set does not change it.
    let merged = format!("{import}\nd = a.merge(b).set_index([\"year\", \"nr\"])\n{model}\n");
    assert_eq!(reports(rule, &merged).len(), 1);
}

#[test]
fn index_that_no_panel_model_reads_is_left_alone() {
    let rule = "time-before-entity-index";
    let index = "d = raw.set_index([\"year\", \"nr\"])";
    let model = "PanelOLS(d.y, d.x)";
    for silent in [
        index,
        &format!("d = raw.set_index([\"nr\", \"year\"])\n{model}"),
        &format!("d = raw.set_index([\"year\", \"month\"])\n{model}"),
        &format!("d = raw.set_index([\"year\", \"nr\", \"x\"])\n{model}"),
        &format!("d = raw.set_index([\"year\", nr])\n{model}"),
        &format!("d = raw.set_index([\"year\", \"nr\"]).swaplevel()\n{model}"),
        &format!("{index}\nd = d.swaplevel()\n{model}"),
        &format!("{index}\nd = other\n{model}"),
        &format!("{index}\nd, e = other\n{model}"),
        &format!("{index}\nd.index = other\n{model}"),
        &format!("{index}\nd.reset_index(inplace=True)\n{model}"),
        &format!("d = a.merge(b)\n{index}\n{model}"),
        &format!("d = pd.concat([raw.set_index([\"year\", \"nr\"])])\n{model}"),
        "raw.set_index([\"year\", \"nr\"])\nPanelOLS(raw.y, raw.x)",
        &format!("{index}\nsm.OLS(d.y, d.x)"),
        &format!("def f():\n    {index}\ndef g(d):\n    {model}"),
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels import PanelOLS\n{silent}\n"),
        );
    }
}

#[test]
fn third_effect_is_dropped() {
    let rule = "too-many-effects";
    assert_fixed(
        rule,
        "\
from linearmodels import PanelOLS
extra = data[[\"occupation\"]]
model = PanelOLS(y, X, entity_effects=True, time_effects=True, other_effects=data.occupation)
model = PanelOLS(y, X, other_effects=extra, entity_effects=True, time_effects=True)
model = PanelOLS.from_formula(\"y ~ x + FixedEffects + TimeEffects\", data, other_effects=extra)
model = PanelOLS.from_formula(formula=\"y ~ EntityEffects + TimeEffects\", data=data, other_effects=pd.cut(z, 3))
",
        "\
from linearmodels import PanelOLS
extra = data[[\"occupation\"]]
model = PanelOLS(y, X, entity_effects=True, time_effects=True)
model = PanelOLS(y, X, entity_effects=True, time_effects=True)
model = PanelOLS.from_formula(\"y ~ x + FixedEffects + TimeEffects\", data)
model = PanelOLS.from_formula(formula=\"y ~ EntityEffects + TimeEffects\", data=data)
",
    );
    let two = "entity_effects=True, time_effects=True";
    let import = "from linearmodels import PanelOLS";
    for silent in [
        &format!("PanelOLS(y, X, {two})"),
        "PanelOLS(y, X, entity_effects=True, other_effects=data.z)",
        "PanelOLS(y, X, entity_effects=True, time_effects=flag, other_effects=data.z)",
        &format!("PanelOLS(y, X, {two}, other_effects=None)"),
        &format!("PanelOLS(y, X, {two}, other_effects=self.effects)"),
        &format!("PanelOLS(y, X, {two}, other_effects=config[\"effects\"])"),
        &format!("PanelOLS(y, X, {two}, other_effects=d.get(\"effects\"))"),
        &format!("z = None\nz = data.z\nPanelOLS(y, X, {two}, other_effects=z)"),
        &format!("def f(z=None):\n    PanelOLS(y, X, {two}, other_effects=z)"),
        &format!(
            "try:\n    PanelOLS(y, X, {two}, other_effects=data.z)\nexcept ValueError:\n    pass"
        ),
        "PanelOLS.from_formula(\"y ~ x + EntityEffects\", data, other_effects=data.z)",
        "PanelOLS.from_formula(\"y ~ EntityEffects + TimeEffects\", data, other_effects=None)",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn statsmodels_covariances_are_translated() {
    let rule = "unknown-cov-type";
    assert_fixed(
        rule,
        "\
from linearmodels import IV2SLS, IVLIML, OLS
iv = IV2SLS(y, exog, endog, instruments).fit(cov_type=\"nonrobust\")
one = OLS(y, X).fit(cov_type='hc1')
two = IVLIML(a, b, c, d).fit(cov_type=(\"HC1\"))
three = OLS(y, X).fit(debiased=True, cov_type=\"HC1\")
four = OLS(y, X).fit(cov_type=\"HC0\")
",
        "\
from linearmodels import IV2SLS, IVLIML, OLS
iv = IV2SLS(y, exog, endog, instruments).fit(cov_type=\"unadjusted\", debiased=True)
one = OLS(y, X).fit(cov_type=\"robust\", debiased=True)
two = IVLIML(a, b, c, d).fit(cov_type=\"robust\", debiased=True)
three = OLS(y, X).fit(debiased=True, cov_type=\"HC1\")
four = OLS(y, X).fit(cov_type=\"robust\")
",
    );
}

#[test]
fn covariances_are_checked_for_each_model() {
    let rule = "unknown-cov-type";
    for (model, bad, good, text) in [
        (
            "PanelOLS",
            "HC1",
            "Driscoll-Kraay",
            "PanelOLS, PooledOLS, RandomEffects and FirstDifferenceOLS take",
        ),
        ("BetweenOLS", "kernel", "conventional", "BetweenOLS takes"),
        ("FamaMacBeth", "clustered", "kernel", "FamaMacBeth takes"),
        (
            "AbsorbingLS",
            "HAC",
            "one-way",
            "OLS, IV2SLS, IVLIML and AbsorbingLS take",
        ),
        (
            "OLS",
            "cluster",
            "KernelCovariance",
            "\"cluster\" is \"clustered\" with clusters=",
        ),
        (
            "IVGMMCUE",
            "HC0",
            "homoskedastic",
            "IVGMM, IVGMMCUE and IVJIVE take",
        ),
        ("IV3SLS", "HC0", "hac", "SUR and IV3SLS take"),
        ("IVSystemGMM", "clustered", "HAC", "IVSystemGMM takes"),
        (
            "LinearFactorModelGMM",
            "unadjusted",
            "robust",
            "The linearmodels factor models take",
        ),
    ] {
        let source = |name| {
            format!(
                "from linearmodels import {model}\nm = {model}(a, b)\nm.fit(cov_type=\"{name}\")\n"
            )
        };
        assert_unfixed(rule, &source(bad), text);
        let message = format!("so cov_type=\"{bad}\" raises an error at fit.");
        assert_unfixed(rule, &source(bad), &message);
        assert_silent(rule, &source(good));
    }
    let import = "from linearmodels import OLS";
    // The options can hold `debiased` too.
    assert_unfixed(
        rule,
        &format!("{import}\nOLS(y, X).fit(cov_type=\"HC1\", **options)\n"),
        "\"HC1\" is \"robust\" with debiased=True",
    );
    for silent in [
        "OLS(y, X).fit(cov_type=name)",
        "OLS(y, X).fit()",
        "sm.OLS(y, X).fit(cov_type=\"HC1\")",
        "with pytest.raises(ValueError):\n    OLS(y, X).fit(cov_type=\"HC1\")",
        "try:\n    OLS(y, X).fit(cov_type=\"HC1\")\nexcept ValueError:\n    pass",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn use_lsdv_is_dropped() {
    let rule = "use-lsdv";
    assert_fixed(
        rule,
        "\
from linearmodels import PanelOLS
result = PanelOLS(y, X, entity_effects=True).fit(use_lsdv=True)
model = PanelOLS(y, X, entity_effects=True)
other = model.fit(use_lsdv=True, cov_type=\"robust\")
",
        "\
from linearmodels import PanelOLS
result = PanelOLS(y, X, entity_effects=True).fit()
model = PanelOLS(y, X, entity_effects=True)
other = model.fit(cov_type=\"robust\")
",
    );
    for silent in [
        "PanelOLS(y, X).fit(use_lsdv=False)",
        "PanelOLS(y, X).fit(use_lsdv=flag)",
        "PanelOLS(y, X).fit(use_lsmr=True)",
        "PooledOLS(y, X).fit(use_lsdv=True)",
        "model.fit(use_lsdv=True)",
    ] {
        assert_silent(
            rule,
            &format!("from linearmodels import PanelOLS, PooledOLS\n{silent}\n"),
        );
    }
}

/// Both rules edit the end of the arguments, and one pass must not leave a comma without an
/// argument before it.
#[test]
fn use_lsdv_and_default_covariance_are_fixed_in_turn() {
    let rules = RuleSet::from_selectors(
        &[
            "linearmodels/panel-default-covariance".to_string(),
            "linearmodels/use-lsdv".to_string(),
        ],
        &[],
    )
    .unwrap();
    let mut source = "from linearmodels import PanelOLS\nPanelOLS(y, X, entity_effects=True).fit(use_lsdv=True)\n".to_string();
    for _ in 0..2 {
        let result = xpx::check_source(&source, Path::new("sample.py"), &rules);
        assert!(result.syntax_error.is_none(), "invalid fix: {source}");
        source = apply_fixes(&source, &result.diagnostics, true).0;
    }
    assert_eq!(
        source,
        "from linearmodels import PanelOLS\nPanelOLS(y, X, entity_effects=True).fit(cov_type=\"clustered\", cluster_entity=True)\n"
    );
}

#[test]
fn weights_are_read_from_the_frame() {
    let rule = "weights-column-name";
    assert_fixed(
        rule,
        "\
from linearmodels import IV2SLS, PooledOLS
model = PooledOLS.from_formula(\"lwage ~ 1 + exper\", data, weights=\"hours\")
model = IV2SLS.from_formula(\"y ~ 1 + x\", weights='w', data=df)
",
        "\
from linearmodels import IV2SLS, PooledOLS
model = PooledOLS.from_formula(\"lwage ~ 1 + exper\", data, weights=data[\"hours\"])
model = IV2SLS.from_formula(\"y ~ 1 + x\", weights=df['w'], data=df)
",
    );
    let import = "from linearmodels import PooledOLS, SUR";
    for call in [
        "PooledOLS(y, X, weights=\"hours\")",
        "PooledOLS.from_formula(\"y ~ x\", load(), weights=\"hours\")",
        "SUR.multivariate_ls(y, X, weights=\"hours\")",
    ] {
        assert_unfixed(
            rule,
            &format!("{import}\n{call}\n"),
            "Pass the column itself, such as data[\"hours\"].",
        );
    }
    for silent in [
        "PooledOLS(y, X, weights=data.hours)",
        "PooledOLS(y, X, weights=name)",
        "PooledOLS(y, X)",
        "smf.wls(\"y ~ x\", data, weights=\"hours\")",
        "with pytest.raises(TypeError):\n    PooledOLS(y, X, weights=\"hours\")",
    ] {
        assert_silent(rule, &format!("{import}\n{silent}\n"));
    }
}

#[test]
fn audit3_linearmodels_regressions() {
    // P0: adjacent operators in formula must not panic.
    let adjacent = "from linearmodels.panel import FirstDifferenceOLS\nFirstDifferenceOLS.from_formula(\"y ~ 1 + + 1\", data)\n";
    let rules =
        RuleSet::from_selectors(&["linearmodels/first-difference-constant".to_string()], &[])
            .unwrap();
    let res = xpx::check_source(adjacent, Path::new("model.py"), &rules);
    assert!(res.syntax_error.is_none());
    assert_eq!(res.diagnostics.len(), 1);
    assert!(res.diagnostics[0].fix.is_none());

    // Used ordering import followed by a later rebinding must not be deleted; trailing comment must not be dropped.
    let used_then_rebound =
        "import linearmodels.__future__.ordering\nprint(linearmodels)\nlinearmodels = None\n";
    assert_unfixed("deprecated-in-linearmodels", used_then_rebound, "ordering");
    let with_comment = "import linearmodels.__future__.ordering  # keep comment\nx = 1\n";
    assert_unfixed("deprecated-in-linearmodels", with_comment, "ordering");

    // Non-repeatable dependent or shadowed len withholds iv-without-exog fix.
    let non_repeat = "from linearmodels import IV2SLS\nIV2SLS(next(samples), None, x, z)\n";
    assert_unfixed("iv-without-exog", non_repeat, "exog is None");
    let shadowed_len =
        "from linearmodels import IV2SLS\ndef f(len):\n    return IV2SLS(y, None, x, z)\n";
    assert_unfixed("iv-without-exog", shadowed_len, "exog is None");

    // Mixed-pack statement deletion in a nested block must never leave an empty function body.
    let mixed = "import pandas as pd\ndef setup():\n    import linearmodels.__future__.ordering\n    pd.set_option(\"mode.copy_on_write\", True)\n";
    let mixed_rules = RuleSet::from_selectors(
        &[
            "linearmodels/deprecated-in-linearmodels".to_string(),
            "pandas/deprecated-in-pandas-3".to_string(),
        ],
        &[],
    )
    .unwrap();
    let mut cur = mixed.to_string();
    for _ in 0..4 {
        let r = xpx::check_source(&cur, Path::new("mix.py"), &mixed_rules);
        assert!(r.syntax_error.is_none(), "invalid python:\n{cur}");
        let (next, n) = apply_fixes(&cur, &r.diagnostics, true);
        if n == 0 {
            break;
        }
        cur = next;
    }
    let final_r = xpx::check_source(&cur, Path::new("mix.py"), &mixed_rules);
    assert!(final_r.syntax_error.is_none(), "invalid python:\n{cur}");
    assert!(final_r.diagnostics.is_empty(), "remaining:\n{cur}");
    assert!(cur.contains("pass"));
}

#[test]
fn audit9a_linearmodels_regressions() {
    let check_rule = |rule: &str, src: &str| {
        let rules = RuleSet::from_selectors(&[format!("linearmodels/{rule}")], &[]).unwrap();
        let res = xpx::check_source(src, Path::new("panel.py"), &rules);
        assert!(res.syntax_error.is_none(), "{:?}", res.syntax_error);
        res.diagnostics
    };

    // P0: inplace=True respects reassignment guard and ignores reads before set_index.
    let reassigned_inplace = "from linearmodels.panel import PanelOLS\nd.set_index(['year', 'id'], inplace=True)\nd = other\nPanelOLS(d.y, d.x)\n";
    assert!(check_rule("time-before-entity-index", reassigned_inplace).is_empty());
    let read_before = "from linearmodels.panel import PanelOLS\nPanelOLS(d.y, d.x)\nd.set_index(['year', 'id'], inplace=True)\n";
    assert!(check_rule("time-before-entity-index", read_before).is_empty());

    // P0: removed-in-linearmodels requires load context on test_linear_constraint.
    let store_attr = "from linearmodels.iv import IV2SLS\nres = IV2SLS(y, x, z, w).fit()\nres.test_linear_constraint = custom\n";
    assert!(check_rule("removed-in-linearmodels", store_attr).is_empty());

    // P1: f-string suppresses hardcoded double-quoted fixes in unknown-cov-type and panel-default-covariance.
    let fstr_cov =
        "from linearmodels.iv import IV2SLS\nx = f\"{IV2SLS(y, x, z, w).fit(cov_type='HC1')}\"\n";
    let diags = check_rule("unknown-cov-type", fstr_cov);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());

    let fstr_panel = "from linearmodels.panel import PanelOLS\nx = f\"{PanelOLS(y, x).fit()}\"\n";
    let diags = check_rule("panel-default-covariance", fstr_panel);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());

    // P1: weights-column-name preserves original identifier spelling for Unicode lookalikes.
    let unicode_id = "from linearmodels.panel import PanelOLS\nPanelOLS.from_formula('y ~ x', \u{ff43}lass, weights='w')\n";
    let diags = check_rule("weights-column-name", unicode_id);
    assert_eq!(diags.len(), 1);
    let fixed_src = apply_fixes(unicode_id, &diags, true).0;
    assert!(
        fixed_src.contains("weights=\u{ff43}lass['w']"),
        "{fixed_src}"
    );
}
