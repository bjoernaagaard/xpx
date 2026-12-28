use std::path::Path;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

#[test]
fn fitted_values_require_three_adjacent_statements_on_one_model() {
    let source = "from statsforecast import StatsForecast as SF
s = SF()
s.forecast(df, h)
s.forecast_fitted_values()
def valid_branch(flag):
    if flag:
        m = SF()
        base = m.forecast(df, h, fitted=False)
        return m.forecast_fitted_values()
def shadow(SF):
    m = SF()
    m.forecast(df)
    return m.forecast_fitted_values()
def other(flag):
    m = SF()
    if flag:
        m.forecast(df)
    m.forecast_fitted_values()
def rebound():
    m = SF()
    m = m.forecast(df)
    m.forecast_fitted_values()
";
    let rules = RuleSet::from_selectors(&["statsforecast".into()], &[]).unwrap();
    let path = Path::new("sample.py");
    let result = xpx::check_source(source, path, &rules);
    assert_eq!(result.diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("s.forecast(df, h, fitted=True)"));
    assert!(fixed.contains("base = m.forecast(df, h, fitted=True)"));
    let after = xpx::check_source(&fixed, path, &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());

    for args in [
        "df, h, extra",
        "df, fitted=flag",
        "df, fitted=True",
        "df, **kwargs",
        "*args",
    ] {
        let src = source.replace("s.forecast(df, h)", &format!("s.forecast({args})"));
        assert_eq!(
            xpx::check_source(&src, path, &rules).diagnostics.len(),
            1,
            "{args}"
        );
    }
}
