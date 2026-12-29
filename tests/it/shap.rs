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

#[test]
fn linear_explainer_deprecated_perturbation_variants() {
    let rule = "linear-explainer-deprecated-perturbation";
    for (before, after) in [
        // Variants 0 to 3: raw background data.
        (
            "shap.LinearExplainer(model, X_train, feature_perturbation=\"interventional\")",
            "shap.LinearExplainer(model, shap.maskers.Independent(X_train))",
        ),
        (
            "shap.LinearExplainer(model, feature_perturbation='interventional', masker=X_train)",
            "shap.LinearExplainer(model, masker=shap.maskers.Independent(X_train))",
        ),
        (
            "shap.LinearExplainer(model, X[:50], feature_perturbation=\"correlation_dependent\", **options)",
            "shap.LinearExplainer(model, shap.maskers.Impute(X[:50]), **options)",
        ),
        (
            "shap.LinearExplainer(model, masker=(X), feature_perturbation=\"correlation_dependent\")",
            "shap.LinearExplainer(model, masker=shap.maskers.Impute((X)))",
        ),
        // Variant 4: an explicit masker decides, whatever the value of the keyword.
        (
            "shap.LinearExplainer(model, shap.maskers.Impute(X), feature_perturbation=mode)",
            "shap.LinearExplainer(model, shap.maskers.Impute(X))",
        ),
        (
            "shap.LinearExplainer(model, masker=maskers.Partition(X), feature_perturbation=\"interventional\")",
            "shap.LinearExplainer(model, masker=maskers.Partition(X))",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    // Variant 5: manual.
    assert_manual(
        rule,
        IMPORTS,
        &[
            "shap.LinearExplainer(model, X, feature_perturbation=mode)",
            "shap.LinearExplainer(model, X, feature_perturbation=\"unknown\")",
            "shap.LinearExplainer(*args, feature_perturbation=\"interventional\")",
            "shap.LinearExplainer(model, feature_perturbation=\"interventional\")",
            // Independent((mean, cov)) raises, and LinearExplainer((mean, cov)) does not.
            "shap.LinearExplainer(model, (mean, cov), feature_perturbation=\"interventional\")",
            "shap.LinearExplainer(model, X,  # rows\n    feature_perturbation=\"interventional\")",
        ],
    );
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.LinearExplainer(model, X)",
            "shap.LinearExplainer(model, X, feature_perturbation=None)",
            "shap.TreeExplainer(model, X, feature_perturbation=\"interventional\")",
        ],
    );
}

#[test]
fn linear_explainer_recognizes_maskers_that_the_call_does_not_spell_out() {
    let rule = "linear-explainer-deprecated-perturbation";
    assert_rewrite(
        rule,
        "import shap\nfrom shap.maskers import Independent\n",
        "shap.LinearExplainer(model, Independent(X), feature_perturbation=\"interventional\")",
        "shap.LinearExplainer(model, Independent(X))",
    );
    assert_rewrite(
        rule,
        "import shap\nbackground = shap.maskers.Impute(X)\n",
        "shap.LinearExplainer(model, background, feature_perturbation=\"interventional\")",
        "shap.LinearExplainer(model, background)",
    );
}

#[test]
fn linear_explainer_fix_names_the_shap_module() {
    let rule = "linear-explainer-deprecated-perturbation";
    assert_rewrite(
        rule,
        "import shap as sh\n",
        "sh.LinearExplainer(model, X, feature_perturbation=\"interventional\")",
        "sh.LinearExplainer(model, sh.maskers.Independent(X))",
    );

    let call = "LinearExplainer(model, X, feature_perturbation=\"interventional\")\n";
    let source = format!("from shap import LinearExplainer\n\n{call}");
    let (fixed, count) = apply_fixes(&source, &check(rule, &source), true);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        "from shap import LinearExplainer\nimport shap\n\nLinearExplainer(model, shap.maskers.Independent(X))\n"
    );

    assert_manual(
        rule,
        "from shap import LinearExplainer\nshap = load()\n",
        &[call],
    );
    let late_import = format!("from shap import LinearExplainer\n{call}import shap\n");
    let diagnostics = check(rule, &late_import);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].fix.is_none());
}

#[test]
fn linear_explainer_removed_feature_dependence() {
    let rule = "linear-explainer-removed-feature-dependence";
    for (before, after) in [
        (
            "shap.LinearExplainer(model, X_train, feature_dependence=\"correlation_dependent\")",
            "shap.LinearExplainer(model, shap.maskers.Impute(X_train))",
        ),
        (
            "shap.LinearExplainer(model, masker=X_train, feature_dependence=\"independent\")",
            "shap.LinearExplainer(model, masker=shap.maskers.Independent(X_train))",
        ),
        (
            "shap.LinearExplainer(model, shap.maskers.Independent(X), feature_dependence=mode)",
            "shap.LinearExplainer(model, shap.maskers.Independent(X))",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_manual(
        rule,
        IMPORTS,
        &[
            "shap.LinearExplainer(model, X, feature_dependence=mode)",
            "shap.LinearExplainer(model, X, feature_dependence=None)",
            "shap.LinearExplainer(*args, feature_dependence=\"independent\")",
        ],
    );
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.LinearExplainer(model, X)",
            "shap.TreeExplainer(model, X, feature_dependence=\"independent\")",
        ],
    );
}

#[test]
fn linear_explainer_rules_converge_on_one_masker() {
    let mut source = "import shap\nshap.LinearExplainer(model, X, feature_dependence=\"correlation_dependent\", feature_perturbation=\"interventional\")\n".to_owned();
    for _ in 0..2 {
        let result = xpx::check_source(&source, Path::new("explain.py"), &RuleSet::default());
        source = apply_fixes(&source, &result.diagnostics, true).0;
    }
    assert!(
        source == "import shap\nshap.LinearExplainer(model, shap.maskers.Independent(X))\n",
        "{source}"
    );
}

#[test]
fn plot_raw_shap_values() {
    let rule = "plot-raw-shap-values";
    for (before, after) in [
        (
            "shap.plots.waterfall(explainer.shap_values(X_val)[0])",
            "shap.plots.waterfall(explainer(X_val)[0])",
        ),
        (
            "shap.plots.beeswarm(max_display=5, shap_values=explainer.shap_values(X_val))",
            "shap.plots.beeswarm(max_display=5, shap_values=explainer(X_val))",
        ),
        (
            "shap.waterfall_plot((shap.TreeExplainer(model)).shap_values(X, y)[0])",
            "shap.waterfall_plot((shap.TreeExplainer(model))(X, y)[0])",
        ),
        (
            "shap.plots.beeswarm(\n    (\n        explainer\n        .shap_values(X)\n    )\n)",
            "shap.plots.beeswarm(\n    (\n        explainer(X)\n    )\n)",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_manual(
        rule,
        IMPORTS,
        &["shap.plots.beeswarm((explainer  # tree\n    .shap_values(X)))"],
    );
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.plots.waterfall(explainer(X_val)[0])",
            "shap.plots.waterfall(shap_values[0])",
            "shap.plots.waterfall(explanation, explainer.shap_values(X))",
            "shap.plots.beeswarm(shap.Explanation(explainer.shap_values(X)))",
            "shap.summary_plot(explainer.shap_values(X))",
            "charts.waterfall(explainer.shap_values(X)[0])",
        ],
    );
}

#[test]
fn tree_explainer_deprecated_approximate() {
    let rule = "tree-explainer-deprecated-approximate";
    for (before, after) in [
        (
            "shap.TreeExplainer(model, approximate=True)",
            "shap.TreeExplainer(model)",
        ),
        (
            "shap.TreeExplainer(approximate=flag, model=model)",
            "shap.TreeExplainer(model=model)",
        ),
        (
            "shap.TreeExplainer(\n    model,  # fast\n    approximate=True,\n)",
            "shap.TreeExplainer(\n    model,  # fast\n    \n)",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_manual(
        rule,
        IMPORTS,
        &["shap.TreeExplainer(\n    model,  # fast\n    approximate=True  # for now\n)"],
    );
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.TreeExplainer(model)(X_val, approximate=True)",
            "explainer.shap_values(X_val, approximate=True)",
            "shap.KernelExplainer(model, bg, approximate=True)",
        ],
    );
}

#[test]
fn tree_explainer_interventional_without_data() {
    let rule = "tree-explainer-interventional-without-data";
    for (before, after) in [
        (
            "shap.TreeExplainer(model, feature_perturbation=\"interventional\")",
            "shap.TreeExplainer(model, feature_perturbation=\"tree_path_dependent\")",
        ),
        (
            "shap.TreeExplainer(model, data=None, feature_perturbation='interventional', **options)",
            "shap.TreeExplainer(model, data=None, feature_perturbation=\"tree_path_dependent\", **options)",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.TreeExplainer(model)",
            "shap.TreeExplainer(model, feature_perturbation=\"auto\")",
            "shap.TreeExplainer(model, bg, feature_perturbation=\"interventional\")",
            "shap.TreeExplainer(model, data=bg, feature_perturbation=\"interventional\")",
            "shap.TreeExplainer(*args, feature_perturbation=\"interventional\")",
            "shap.TreeExplainer(model, feature_perturbation=\"interventional\", **options)",
        ],
    );
}

#[test]
fn tree_explainer_path_dependent_model_output() {
    let rule = "tree-explainer-path-dependent-model-output";
    for (before, after) in [
        (
            "shap.TreeExplainer(model, model_output=\"probability\")",
            "shap.TreeExplainer(model, model_output=\"raw\")",
        ),
        (
            "shap.TreeExplainer(model, data=None, model_output='log_loss')",
            "shap.TreeExplainer(model, data=None, model_output=\"raw\")",
        ),
        (
            "shap.TreeExplainer(model, bg, feature_perturbation=\"tree_path_dependent\", model_output=\"predict_proba\")",
            "shap.TreeExplainer(model, bg, feature_perturbation=\"tree_path_dependent\", model_output=\"raw\")",
        ),
        (
            "shap.TreeExplainer(model, model_output=f\"{kind}\")",
            "shap.TreeExplainer(model, model_output=\"raw\")",
        ),
    ] {
        assert_rewrite(rule, IMPORTS, before, after);
    }
    assert_clean(
        rule,
        IMPORTS,
        &[
            "shap.TreeExplainer(model, model_output=\"raw\")",
            "shap.TreeExplainer(model, model_output=output)",
            "shap.TreeExplainer(model, bg, model_output=\"probability\")",
            "shap.TreeExplainer(model, data=bg, model_output=\"probability\")",
            "shap.TreeExplainer(*args, model_output=\"probability\")",
            "shap.TreeExplainer(model, model_output=\"probability\", **options)",
        ],
    );
}

#[test]
fn audit9a_shap_regressions() {
    let check_rule = |rule: &str, src: &str| {
        let rules = RuleSet::from_selectors(&[format!("shap/{rule}")], &[]).unwrap();
        let res = xpx::check_source(src, Path::new("explain.py"), &rules);
        assert!(res.syntax_error.is_none(), "{:?}", res.syntax_error);
        res.diagnostics
    };

    // P0: ambiguously imported masker does not count as an explicit masker.
    let ambig = "from shap import LinearExplainer\nfrom shap.maskers import Independent\nIndependent = wrap\nLinearExplainer(model, Independent(X), feature_perturbation='interventional')\n";
    let diags = check_rule("linear-explainer-deprecated-perturbation", ambig);
    assert_eq!(diags.len(), 1);
    let fixed_ambig = apply_fixes(ambig, &diags, true).0;
    assert!(
        fixed_ambig.contains("shap.maskers.Independent(Independent(X))"),
        "{fixed_ambig}"
    );

    // P1: class-body LinearExplainer before late `import shap` withholds masker wrap fix.
    let late_shap = "from shap import LinearExplainer\nclass C:\n    e = LinearExplainer(model, X, feature_perturbation='interventional')\nimport shap\n";
    let diags = check_rule("linear-explainer-deprecated-perturbation", late_shap);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());

    // P1: f-string suppresses hardcoded double-quoted replacement in replace_keyword_value.
    let fstr = "import shap\nx = f\"{shap.TreeExplainer(model, model_output='probability')}\"\n";
    let diags = check_rule("tree-explainer-path-dependent-model-output", fstr);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());
}
