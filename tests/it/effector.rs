use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("effector/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("effects.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn ale_non_fixed_binning_detects_adaptive_strings_and_partitioners() {
    let source = r#"import effector
from effector import ALE, RHALE
from effector.axis_partitioning import Agglomerative, DynamicProgramming, Fixed, Greedy, Quantile

ale = effector.ALE(X_val, model.predict)
ale.fit("all", binning_method="dp")
ale.fit("wind", binning_method=DynamicProgramming(max_nof_bins=20))
ale.fit("wind", binning_method=Agglomerative())
ale.fit("wind", binning_method=Quantile())
ale.fit("wind", binning_method=Greedy())
ALE(X_val, model.predict).fit("all", binning_method="quantile")

# Negative cases
ale.fit("all", binning_method="fixed")
ale.fit("wind", binning_method=Fixed(nof_bins=15))
rhale = RHALE(X_val, model.predict)
rhale.fit("all", binning_method="dp")
rhale.fit("wind", binning_method=DynamicProgramming())
"#;
    let diags = check("ale-non-fixed-binning", source);
    assert_eq!(diags.len(), 6);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 6);
    assert!(fixed.contains(r#"ale.fit("all", binning_method="fixed")"#));
    assert!(fixed.contains(r#"ALE(X_val, model.predict).fit("all", binning_method="fixed")"#));
    assert!(check("ale-non-fixed-binning", &fixed).is_empty());
}

#[test]
fn deprecated_get_feature_types_covers_qualified_safe_fix_and_from_imports() {
    let source = r"import effector
import effector as eff
from effector import utils
from effector.utils import get_feature_types

a = effector.utils.get_feature_types(X)
b = eff.utils.get_feature_types(X)
c = utils.get_feature_types(X)
d = get_feature_types(X)
ok = effector.ingestion.infer_feature_types(X)
";
    let diags = check("deprecated-get-feature-types", source);
    assert_eq!(diags.len(), 4);
    assert!(
        diags[0]
            .fix
            .as_ref()
            .is_some_and(|f| f.applicability().is_safe())
    );
    assert!(
        diags[1]
            .fix
            .as_ref()
            .is_some_and(|f| f.applicability().is_safe())
    );
    assert!(diags[2].fix.is_none());
    assert!(diags[3].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 2);
    assert!(fixed.contains("a = effector.ingestion.infer_feature_types(X)"));
    assert!(fixed.contains("b = eff.ingestion.infer_feature_types(X)"));
    assert_eq!(check("deprecated-get-feature-types", &fixed).len(), 2);
}

#[test]
fn deprecated_greedy_binning_covers_keyword_safe_fix_and_greedy_ctor() {
    let source = r#"import effector
from effector import RHALE
from effector.axis_partitioning import Agglomerative, Greedy

rhale = RHALE(X_val, model.predict)
rhale.fit("all", binning_method="greedy")
rhale.fit("wind", binning_method=Greedy())
rhale.fit("wind", binning_method=effector.axis_partitioning.Greedy(max_nof_bins=10))
rhale.fit("all", binning_method="agglomerative")
rhale.fit("wind", binning_method=Agglomerative())
"#;
    let diags = check("deprecated-greedy-binning", source);
    assert_eq!(diags.len(), 3);
    assert!(
        diags[0]
            .fix
            .as_ref()
            .is_some_and(|f| f.applicability().is_safe())
    );
    assert!(diags[1].fix.is_none());
    assert!(diags[2].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"rhale.fit("all", binning_method="agglomerative")"#));
    assert_eq!(check("deprecated-greedy-binning", &fixed).len(), 2);

    // Unrelated calls with binning_method="greedy" still diagnose per spec, but do not receive a safe rewrite.
    let unrelated = r#"import effector
custom(binning_method="greedy")
"#;
    let unrelated_diags = check("deprecated-greedy-binning", unrelated);
    assert_eq!(unrelated_diags.len(), 1);
    assert!(unrelated_diags[0].fix.is_none());
}

#[test]
fn feature_effect_uncentered_plot_detects_and_fixes_centering_false() {
    let source = r#"import effector
from effector import ALE, FeatureEffect

fe = FeatureEffect(X_val, model.predict)
fe.plot("wind", centering=False, show_plot=False)
effector.FeatureEffect(X_val, model.predict).plot("wind", centering=False)

# Negative cases
fe.plot("wind", centering="zero_integral", show_plot=False)
fe.plot("wind", centering="zero_start")
fe.plot("wind", centering=True)
ale = ALE(X_val, model.predict)
ale.plot("wind", centering=False)
"#;
    let diags = check("feature-effect-uncentered-plot", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"fe.plot("wind", centering="zero_integral", show_plot=False)"#));
    assert!(fixed.contains(
        r#"effector.FeatureEffect(X_val, model.predict).plot("wind", centering="zero_integral")"#
    ));
    assert!(check("feature-effect-uncentered-plot", &fixed).is_empty());
}

#[test]
fn find_regions_feature_conflict_covers_both_and_neither_variants() {
    let source = r#"from effector import ALE

ale = ALE(X_val, model.predict)
a = ale.find_regions("wind", features="heterogeneous")
b = ale.find_regions(feature="wind", features="heterogeneous")
c = ale.find_regions()
d = ale.find_regions(feature=None)
e = ale.find_regions(feature=None, features=None)
f = ale.find_regions(None)

# Negative cases
ok1 = ale.find_regions("wind")
ok2 = ale.find_regions(0)
ok3 = ale.find_regions(feature="wind")
ok4 = ale.find_regions(feature="wind", features=None)
ok5 = ale.find_regions(features="heterogeneous")
ok6 = ale.find_regions(feature=None, features=["wind", "solar"])
ok7 = ale.find_regions(None, features="heterogeneous")
ok8 = ale.find_regions(*region_args)
ok9 = ale.find_regions(**region_kwargs)
"#;
    let diags = check("find-regions-feature-conflict", source);
    assert_eq!(diags.len(), 6);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_some());
    assert!(diags[2..].iter().all(|d| d.fix.is_none()));

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"a = ale.find_regions(None, features="heterogeneous")"#));
    assert!(fixed.contains(r#"b = ale.find_regions(features="heterogeneous")"#));
    assert_eq!(check("find-regions-feature-conflict", &fixed).len(), 4);
}

#[test]
fn invalid_shap_backend_detects_unknown_strings_and_fixes_to_shap() {
    let source = r#"import effector
from effector import ShapDP

a = ShapDP(X_val, model.predict, backend="tree")
b = effector.ShapDP(X_val, model.predict, backend="kernel")
ok1 = ShapDP(X_val, model.predict, backend="shap")
ok2 = ShapDP(X_val, model.predict, backend="shapiq")
ok3 = ShapDP(X_val, model.predict)
ok4 = ShapDP(X_val, model.predict, backend=chosen_backend)
"#;
    let diags = check("invalid-shap-backend", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"a = ShapDP(X_val, model.predict, backend="shap")"#));
    assert!(fixed.contains(r#"b = effector.ShapDP(X_val, model.predict, backend="shap")"#));
    assert!(check("invalid-shap-backend", &fixed).is_empty());
}

#[test]
fn mask_and_rule_conflict_covers_all_query_methods_and_removes_rule() {
    let source = r#"from effector import ALE

ale = ALE(X_val, model.predict)
a = ale.eval("wind", xs, mask=tight_mask, rule="interconnector < 200")
b = ale.eval_heter("wind", xs, mask=tight_mask, rule="x > 0")
c = ale.heter_score("wind", mask=tight_mask, rule="x > 0")
d = ale.importance("wind", mask=tight_mask, rule="x > 0")
e = ale.importances(mask=tight_mask, rule="x > 0")
f = ale.plot("wind", mask=tight_mask, rule="x > 0")
g = ale.payload("wind", mask=tight_mask, rule="x > 0")

# Negative cases
ok1 = ale.eval("wind", xs, rule="interconnector < 200")
ok2 = ale.eval("wind", xs, mask=tight_mask, rule=None)
ok3 = ale.eval("wind", xs, mask=None, rule="x > 0")
ok4 = ale.other("wind", mask=tight_mask, rule="x > 0")
"#;
    let diags = check("mask-and-rule-conflict", source);
    assert_eq!(diags.len(), 7);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 7);
    assert!(fixed.contains(r#"a = ale.eval("wind", xs, mask=tight_mask)"#));
    assert!(fixed.contains("e = ale.importances(mask=tight_mask)"));
    assert!(check("mask-and-rule-conflict", &fixed).is_empty());
}

#[test]
fn unseeded_random_state_covers_all_entrypoints_and_removes_none() {
    let source = r"import effector
from effector import ALE, DerPDP, FeatureEffect, PDP, RHALE, ShapDP, explain

a = effector.ALE(X_val, model.predict, random_state=None)
b = RHALE(X_val, model.predict, random_state=None)
c = PDP(X_val, model.predict, random_state=None)
d = DerPDP(X_val, model.predict, random_state=None)
e = ShapDP(X_val, model.predict, random_state=None)
f = FeatureEffect(X_val, model.predict, random_state=None)
g = explain(X_val, model.predict, random_state=None)

# Negative cases
ok1 = ALE(X_val, model.predict, random_state=0)
ok2 = ALE(X_val, model.predict)
";
    let diags = check("unseeded-random-state", source);
    assert_eq!(diags.len(), 7);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 7);
    assert!(fixed.contains("a = effector.ALE(X_val, model.predict)"));
    assert!(fixed.contains("g = explain(X_val, model.predict)"));
    assert!(check("unseeded-random-state", &fixed).is_empty());
}
