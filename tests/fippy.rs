use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("fippy/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("importance.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn shapley_parallel_n_jobs_flags_non_one_and_removes_kwarg() {
    let source = r#"import fippy

def run(explainer, X_val, y_val):
    a = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=-1)
    b = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=2)
    c = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=1)
    d = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)
    return a, b, c, d
"#;
    let diags = check("shapley-parallel-n-jobs", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(
        r#"a = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)"#
    ));
    assert!(fixed.contains(
        r#"b = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)"#
    ));
    assert!(check("shapley-parallel-n-jobs", &fixed).is_empty());
}

#[test]
fn scalar_loss_function_rewrites_mse_mae_and_flags_other_metrics() {
    let source = r"from fippy import Explainer
from sklearn.metrics import mean_absolute_error, mean_squared_error, r2_score

def build(model, X_train):
    a = Explainer(model.predict, X_train, loss=mean_absolute_error)
    b = Explainer(model.predict, X_train, mean_squared_error)
    c = Explainer(model.predict, X_train, loss=r2_score)
    return a, b, c
";
    let diags = check("scalar-loss-function", source);
    assert_eq!(diags.len(), 3);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_some());
    assert!(diags[2].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("import fippy\n"));
    assert!(fixed.contains("loss=fippy.losses.absolute_error)"));
    assert!(fixed.contains("X_train, fippy.losses.squared_error)"));
    // Only the non-fixable r2_score diagnostic should remain.
    assert_eq!(check("scalar-loss-function", &fixed).len(), 1);

    // Shadowed `fippy` parameter must withhold fix that would emit `fippy.losses.*`.
    let shadowed = r"from fippy import Explainer
from sklearn.metrics import mean_squared_error

def build(fippy, model, X_train):
    return Explainer(model.predict, X_train, loss=mean_squared_error)
";
    let shadowed_diags = check("scalar-loss-function", shadowed);
    assert_eq!(shadowed_diags.len(), 1);
    assert!(shadowed_diags[0].fix.is_none());
}

#[test]
fn importance_on_training_rows_matches_train_names_and_excludes_holdouts() {
    let source = r"import fippy

def run(explainer, X_train, training_df, X_tr, X_val, X_train_val, X_test, y):
    a = explainer.loco(X_train, y)
    b = explainer.pfi(X=training_df, y=y)
    c = explainer.cfi(X_tr, y)
    d = explainer.loco(X_val, y)
    e = explainer.pfi(X_train_val, y)
    f = explainer.sage(X_test, y)
    return a, b, c, d, e, f
";
    let diags = check("importance-on-training-rows", source);
    assert_eq!(diags.len(), 3);
    assert!(diags[0].message.contains("(X_train)"));
    assert!(diags[1].message.contains("(training_df)"));
    assert!(diags[2].message.contains("(X_tr)"));
}

#[test]
fn marginalize_missing_n_samples_covers_both_variants_and_fixes() {
    let source = r#"import fippy

def run(explainer, X_val, y_val, kw):
    a = explainer.loo(X_val, y_val, "marginalize", distribution="marginal")
    b = explainer.shapley(X_val, y_val, restriction="marginalize", n_samples=None)
    c = explainer.loo(X_val, y_val, "resample", distribution="marginal", n_samples=20)
    d = explainer.loo(X_val, y_val, "marginalize", **kw)
    e = explainer.loo(X_val, y_val, "resample", n_samples=None)
    f = explainer.loo(X_val, y_val, "marginalize", n_samples=50)
    return a, b, c, d, e, f
"#;
    let diags = check("marginalize-missing-n-samples", source);
    assert_eq!(diags.len(), 3);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 3);
    assert!(fixed.contains(
        r#"a = explainer.loo(X_val, y_val, "marginalize", distribution="marginal", n_samples=100)"#
    ));
    assert!(fixed.contains(
        r#"b = explainer.shapley(X_val, y_val, restriction="marginalize", n_samples=100)"#
    ));
    assert!(
        fixed.contains(r#"c = explainer.loo(X_val, y_val, "resample", distribution="marginal")"#)
    );
    assert!(check("marginalize-missing-n-samples", &fixed).is_empty());
}

#[test]
fn refit_incompatible_args_deletes_forbidden_kwargs_and_flags_missing_learner() {
    let source = r#"import fippy

def run(explainer, learner, X_val, y_val, kw):
    a = explainer.loo(X_val, y_val, "refit", distribution="marginal", n_samples=20, learner=learner)
    b = explainer.shapley(X_val, y_val, restriction="refit")
    c = explainer.loo(X_val, y_val, "refit", learner=None)
    d = explainer.loo(X_val, y_val, "refit", learner=learner)
    e = explainer.loo(X_val, y_val, "refit", **kw)
    return a, b, c, d, e
"#;
    let diags = check("refit-incompatible-args", source);
    assert_eq!(diags.len(), 3);
    assert!(diags[0].fix.is_some());
    assert!(diags[1].fix.is_none());
    assert!(diags[2].fix.is_none());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"a = explainer.loo(X_val, y_val, "refit", learner=learner)"#));
    assert_eq!(check("refit-incompatible-args", &fixed).len(), 2);
}

#[test]
fn loco_missing_set_y_train_tracks_construction_and_reassignment() {
    let source = r#"import fippy
from fippy.losses import absolute_error

def run(model, learner, X_train, y_train, X_val, y_val, passed_in):
    e = fippy.Explainer(model.predict, X_train, loss=absolute_error)
    a = e.loco(X_val, y_val, learner=learner)
    b = e.shapley(X_val, y_val, restriction="refit", learner=learner)
    e.set_y_train(y_train)
    c = e.loco(X_val, y_val, learner=learner)
    d = passed_in.loco(X_val, y_val, learner=learner)
    e = fippy.Explainer(model.predict, X_train, loss=absolute_error)
    f = e.loo(X_val, y_val, "refit", learner=learner)
    return a, b, c, d, f
"#;
    let diags = check("loco-missing-set-y-train", source);
    assert_eq!(diags.len(), 3);

    // Uncalled nested function must not suppress LOCO error; shadowed lambda/comp must not inherit outer Explainer.
    let scope_cases = r"import fippy
from fippy.losses import absolute_error

def run(model, learner, X_train, y_train, X_val, y_val, others):
    e = fippy.Explainer(model.predict, X_train, loss=absolute_error)
    def setup():
        e.set_y_train(y_train)
    fn = lambda e: e.loco(X_val, y_val, learner=learner)
    comp = [e.loco(X_val, y_val, learner=learner) for e in others]
    bad = e.loco(X_val, y_val, learner=learner)
    return setup, fn, comp, bad
";
    let scope_diags = check("loco-missing-set-y-train", scope_cases);
    assert_eq!(scope_diags.len(), 1);
}

#[test]
fn conditional_without_sampler_covers_both_variants_and_positional_sampler() {
    let source = r#"import fippy
from fippy.losses import absolute_error
from fippy.samplers import GaussianSampler

def run(model, X_train, X_val, y_val):
    no_s = fippy.Explainer(model.predict, X_train, loss=absolute_error)
    a = no_s.cfi(X_val, y_val)
    b = no_s.rfi(X_val, y_val, G=["x"])
    c = no_s.sage(X_val, y_val, distribution="conditional", n_samples=20)
    d = no_s.loo(X_val, y_val, "resample", distribution="marginal", G=["wind"])
    none_s = fippy.Explainer(model.predict, X_train, loss=absolute_error, sampler=None)
    e = none_s.shapley(X_val, y_val, "marginalize", distribution="conditional", n_samples=20)
    pos_s = fippy.Explainer(model.predict, X_train, absolute_error, GaussianSampler(X_train))
    ok1 = pos_s.cfi(X_val, y_val)
    ok2 = no_s.loo(X_val, y_val, "resample", distribution="marginal", G=None)
    return a, b, c, d, e, ok1, ok2
"#;
    let diags = check("conditional-without-sampler", source);
    assert_eq!(diags.len(), 5);
    assert!(diags[3].fix.is_some());

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"d = no_s.loo(X_val, y_val, "resample", distribution="marginal")"#));
    assert_eq!(check("conditional-without-sampler", &fixed).len(), 4);
}
