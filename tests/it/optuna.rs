use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check_path(rule: &str, path: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("optuna/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new(path), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    check_path(rule, "study.py", source)
}

#[test]
fn deprecated_suggest_api_rewrites_all_three_variants_safely() {
    let source = r#"import optuna

def objective(trial):
    a = trial.suggest_uniform("u", 0.0, 1.0)
    b = trial.suggest_loguniform("lr", 1e-4, 1e-1)
    c = trial.suggest_discrete_uniform("du", 0.0, 1.0, 0.1)
    d = trial.suggest_discrete_uniform("dp", 0.0, (1.0), (0.1))
    return a + b + c + d
"#;
    let diags = check("deprecated-suggest-api", source);
    assert_eq!(diags.len(), 4);

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 4);
    assert!(fixed.contains(r#"a = trial.suggest_float("u", 0.0, 1.0)"#));
    assert!(fixed.contains(r#"b = trial.suggest_float("lr", 1e-4, 1e-1, log=True)"#));
    assert!(fixed.contains(r#"c = trial.suggest_float("du", 0.0, 1.0, step=0.1)"#));
    assert!(fixed.contains(r#"d = trial.suggest_float("dp", 0.0, (1.0), step=(0.1))"#));
    assert!(check("deprecated-suggest-api", &fixed).is_empty());
}

#[test]
fn deprecated_suggest_api_withholds_safe_fix_on_unrelated_receiver_and_named_expr() {
    let source = r#"import optuna
import other

def objective(trial):
    a = other.suggest_uniform("u", 0.0, 1.0)
    b = trial.suggest_discrete_uniform("du", 0.0, 1.0, q := 0.1)
    c = trial.suggest_discrete_uniform("dp", 0.0, 1.0, (r := 0.1))
    return a + b + c
"#;
    let diags = check("deprecated-suggest-api", source);
    assert_eq!(diags.len(), 3);
    assert!(diags[0].fix.is_none());
    assert!(diags[1].fix.is_none());
    assert!(diags[2].fix.is_some());

    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"c = trial.suggest_float("dp", 0.0, 1.0, step=(r := 0.1))"#));
}

#[test]
fn log_distribution_nonpositive_low_handles_positional_and_keyword() {
    let source = r#"import optuna

def objective(trial):
    a = trial.suggest_float("a", 0.0, 1.0, log=True)
    b = trial.suggest_float("b", low=-0.5, high=1.0, log=True)
    c = trial.suggest_int("c", 0, 10, log=True)
    d = trial.suggest_int("d", low=-2, high=10, log=True)
    e = trial.suggest_float("e", 0.0, 1.0)
    f = trial.suggest_float("f", 1e-4, 1.0, log=True)
    g = trial.suggest_int("g", 1, 10, log=True)
    return a + b + c + d + e + f + g
"#;
    let diags = check("log-distribution-nonpositive-low", source);
    assert_eq!(diags.len(), 4);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains(r#"a = trial.suggest_float("a", 1e-4, 1.0, log=True)"#));
    assert!(fixed.contains(r#"b = trial.suggest_float("b", low=1e-4, high=1.0, log=True)"#));
    assert!(fixed.contains(r#"c = trial.suggest_int("c", 1, 10, log=True)"#));
    assert!(fixed.contains(r#"d = trial.suggest_int("d", low=1, high=10, log=True)"#));
    assert!(check("log-distribution-nonpositive-low", &fixed).is_empty());
}

#[test]
fn log_with_step_allows_none_and_int_step_one() {
    let source = r#"import optuna

def objective(trial):
    a = trial.suggest_float("f", 0.01, 1.0, step=0.01, log=True)
    b = trial.suggest_int("n_estimators", 20, 400, step=10, log=True)
    c = trial.suggest_float("f_none", 0.01, 1.0, step=None, log=True)
    d = trial.suggest_int("i_one", 1, 10, step=1, log=True)
    e = trial.suggest_int("i_none", 1, 10, step=None, log=True)
    f = trial.suggest_int("i_nolog", 1, 10, step=2)
    return a + b + c + d + e + f
"#;
    let diags = check("log-with-step", source);
    assert_eq!(diags.len(), 2);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"a = trial.suggest_float("f", 0.01, 1.0, log=True)"#));
    assert!(fixed.contains(r#"b = trial.suggest_int("n_estimators", 20, 400, log=True)"#));
    assert!(check("log-with-step", &fixed).is_empty());
}

#[test]
fn sampler_seed_goes_before_the_comma_but_not_across_comments_or_generators() {
    let source = "from optuna.samplers import TPESampler
TPESampler(((1)),)
TPESampler( # leave alone
)
TPESampler((x for x in trials))
";
    let diags = check("unseeded-sampler", source);
    assert_eq!(diags.len(), 3);
    let (fixed, _) = apply_fixes(source, &diags, true);
    assert_eq!(fixed, source.replace("((1)),", "((1)), seed=0,"));
}

#[test]
fn unseeded_sampler_checks_all_samplers_ignores_and_scoping() {
    let source = r"import optuna
from optuna.samplers import (
    CmaEsSampler,
    GPSampler,
    NSGAIIISampler,
    NSGAIISampler,
    QMCSampler,
    RandomSampler,
    TPESampler,
)
from torch.utils.data import RandomSampler as TorchRandomSampler

s1 = optuna.samplers.TPESampler()
s2 = CmaEsSampler(n_startup_trials=5)
s3 = GPSampler()
s4 = QMCSampler()
s5 = NSGAIISampler()
s6 = NSGAIIISampler()
s7 = RandomSampler()
ok1 = TPESampler(seed=0)
ok2 = TPESampler(**kwargs)
ok3 = TPESampler(*args)
ok4 = TorchRandomSampler(data)
";
    let diags = check("unseeded-sampler", source);
    assert_eq!(diags.len(), 7);

    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 7);
    assert!(fixed.contains("s1 = optuna.samplers.TPESampler(seed=0)"));
    assert!(fixed.contains("s2 = CmaEsSampler(n_startup_trials=5, seed=0)"));
    assert!(fixed.contains("s7 = RandomSampler(seed=0)"));
    assert!(check("unseeded-sampler", &fixed).is_empty());

    for ignored in [
        "tests/study.py",
        "pkg/tests/sub/study.py",
        "pkg/test_study.py",
        "pkg/study_test.py",
        "pkg/conftest.py",
    ] {
        assert!(
            check_path("unseeded-sampler", ignored, source).is_empty(),
            "expected {ignored} to be ignored"
        );
    }
}

#[test]
fn study_directions_require_an_unambiguous_optuna_import() {
    let source = r#"from optuna.study import create_study as make
import optuna as opt
make(direction="minimize", directions=choices, sampler=s)
make(directions=choices, direction=(  # preserve this
    choice))
make(direction=None, directions=choices)
make(direction=choice, directions=None)
other.create_study(direction=choice, directions=choices)
def f(make):
    make(direction=choice, directions=choices)
opt = other
opt.create_study(direction=choice, directions=choices)
"#;
    let rule = "direction-and-directions";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("make(directions=choices, sampler=s)"));
    assert!(fixed.contains("# preserve this"));
    assert_eq!(check(rule, &fixed).len(), 1);
}
