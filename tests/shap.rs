use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::diagnostics::Applicability;
use xpx::registry::RuleSet;

const IMPORTS: &str = "import shap\n";

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("shap/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("explain.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

/// Assert that `rule` reports the whole of `before` once and rewrites it to `after`.
fn assert_rewrite(rule: &str, imports: &str, before: &str, after: &str) {
    let source = format!("{imports}{before}\n");
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 1, "{before}");
    assert_eq!(&source[diagnostics[0].range], before);
    let fix = diagnostics[0].fix.as_ref().expect(before);
    assert_eq!(fix.applicability(), Applicability::Unsafe);
    let (fixed, count) = apply_fixes(&source, &diagnostics, true);
    assert_eq!(count, 1, "{before}");
    assert_eq!(fixed, format!("{imports}{after}\n"));
    assert!(check(rule, &fixed).is_empty(), "{fixed}");
}

/// Assert that `rule` reports each call and gives no fix.
fn assert_manual(rule: &str, imports: &str, calls: &[&str]) {
    for call in calls {
        let diagnostics = check(rule, &format!("{imports}{call}\n"));
        assert_eq!(diagnostics.len(), 1, "{call}");
        assert!(diagnostics[0].fix.is_none(), "{call}");
    }
}

fn assert_clean(rule: &str, imports: &str, calls: &[&str]) {
    for call in calls {
        let diagnostics = check(rule, &format!("{imports}{call}\n"));
        assert!(diagnostics.is_empty(), "{call}");
    }
}

#[test]
fn beeswarm_ax_with_plot_size() {
    let rule = "beeswarm-ax-with-plot-size";
    for (before, after) in [
        (
            "shap.plots.beeswarm(explanation, ax=ax, show=False)",
            "shap.plots.beeswarm(explanation, ax=ax, plot_size=None, show=False)",
        ),
        (
            "shap.plots.beeswarm(e, ax=axes[0], plot_size=(8, 4))",
            "shap.plots.beeswarm(e, ax=axes[0], plot_size=None)",
        ),
        (
            "shap.plots.beeswarm(\n    e,\n    ax=(ax),  # left panel\n)",
            "shap.plots.beeswarm(\n    e,\n    ax=(ax), plot_size=None,  # left panel\n)",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_manual(
        rule,
        IMPORTS,
        &["shap.plots.beeswarm(e, ax=ax, plot_size=(\n    8,  # wide\n    4,\n))"],
    );
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.plots.beeswarm(e, ax=ax, plot_size=None)",
            "shap.plots.beeswarm(e, ax=None)",
            "shap.plots.beeswarm(e, plot_size=(8, 4))",
            "shap.plots.beeswarm(e, ax=ax, **options)",
            "shap.plots.bar(e, ax=ax)",
            "seaborn.beeswarm(e, ax=ax)",
        ],
    );
}

#[test]
fn explainer_background_from_test() {
    let rule = "explainer-background-from-test";
    assert_manual(
        rule,
        IMPORTS,
        &[
            "shap.TreeExplainer(model, X_test)",
            "shap.Explainer(model, masker=x_holdout)",
            "shap.KernelExplainer(model.predict, data=XTest)",
            "shap.LinearExplainer(model, test_rows, link=link)",
            "shap.PermutationExplainer(model, xtest_scaled)",
            "shap.explainers.TreeExplainer(model=model, data=HOLDOUT)",
        ],
    );
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.TreeExplainer(model, X_train)",
            "shap.TreeExplainer(model, shap.sample(X_test, 100))",
            "shap.TreeExplainer(model, X_test_bg)",
            "shap.TreeExplainer(model, train_test)",
            "shap.TreeExplainer(model, latest)",
            "shap.TreeExplainer(X_test)",
            "shap.TreeExplainer(model, feature_names=X_test)",
            "shap.DeepExplainer(model, X_test)",
            "other.TreeExplainer(model, X_test)",
        ],
    );
}

#[test]
fn kernel_explainer_l1_reg_auto() {
    let rule = "kernel-explainer-l1-reg-auto";
    for (before, after) in [
        (
            "kernel_explainer.shap_values(X_val, l1_reg=\"auto\")",
            "kernel_explainer.shap_values(X_val, l1_reg=\"num_features(10)\")",
        ),
        (
            "shap.KernelExplainer(f, bg).shap_values(X_val, l1_reg='auto', silent=True)",
            "shap.KernelExplainer(f, bg).shap_values(X_val, l1_reg=\"num_features(10)\", silent=True)",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_clean(
        rule,
        IMPORTS,
        &[
            "kernel.shap_values(X_val)",
            "kernel.shap_values(X_val, l1_reg=\"aic\")",
            "kernel.shap_values(X_val, l1_reg=0.1)",
            "kernel(X_val, l1_reg=\"auto\")",
            "shap_values(X_val, l1_reg=\"auto\")",
        ],
    );
}

#[test]
fn legacy_bar_plot() {
    let rule = "legacy-bar-plot";
    assert_manual(
        rule,
        IMPORTS,
        &["shap.bar_plot(values, feature_names=cols)"],
    );
    assert_manual(rule, "from shap import bar_plot as bar\n", &["bar(values)"]);
    assert_clean(
        rule,
        IMPORTS,
        &["shap.plots.bar(explanation)", "charts.bar_plot(values)"],
    );
}
