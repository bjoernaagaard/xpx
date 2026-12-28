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
