use std::path::Path;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn check(source: &str) -> xpx::FileCheckResult {
    let rules = RuleSet::from_selectors(&["utilsforecast".to_string()], &[]).expect("valid pack");
    xpx::check_source(source, Path::new("sample.py"), &rules)
}

#[test]
fn future_exog_zero_horizon_flags_default_zero_negative_and_autofixes() {
    let source = "\
from utilsforecast.feature_engineering import future_exog_to_historic

a = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"])
b = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"], h=0)
c = future_exog_to_historic(df, \"D\", [\"temp\"], -3)
ok1 = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"], h=7)
ok2 = future_exog_to_historic(df, \"D\", [\"temp\"], 7)
ok3 = future_exog_to_historic(df, **opts)
ok_dyn = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"], h=-n)
ok_double = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"], h=-(-7))

def shadowed(future_exog_to_historic):
    return future_exog_to_historic(df, freq=\"D\", features=[\"temp\"])
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![3, 4, 5]);

    let (fixed, count) = apply_fixes(source, &res.diagnostics, true);
    assert_eq!(count, 3);
    assert!(
        fixed.contains("a = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"], h=1)")
    );
    assert!(
        fixed.contains("b = future_exog_to_historic(df, freq=\"D\", features=[\"temp\"], h=1)")
    );
    assert!(fixed.contains("c = future_exog_to_historic(df, \"D\", [\"temp\"], 1)"));
    assert!(check(&fixed).diagnostics.is_empty());
}

#[test]
fn mase_without_train_df_handles_direct_partial_and_shadowing() {
    let source = "\
import functools
from functools import partial
from utilsforecast.evaluation import evaluate
from utilsforecast.losses import mae, mase

def run(forecasts, train, opts):
    bad1 = evaluate(forecasts, [mae, partial(mase, seasonality=7)])
    bad2 = evaluate(forecasts, metrics=(functools.partial(mase, seasonality=7),), train_df=None)
    bad3 = evaluate(forecasts, [mase])
    ok1 = evaluate(forecasts, metrics=[partial(mase, seasonality=7)], train_df=train)
    ok2 = evaluate(forecasts, [mase], \"id\", train)
    ok3 = evaluate(forecasts, [mase], **opts)
    ok4 = evaluate(forecasts, [mae])
    return bad1, bad2, bad3, ok1, ok2, ok3, ok4

def shadowed(evaluate, mase, forecasts):
    return evaluate(forecasts, [mase])
";
    let res = check(source);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![7, 8, 9]);
    assert!(
        res.diagnostics
            .iter()
            .all(|d| d.rule.id == "utilsforecast/mase-without-train-df")
    );
}
