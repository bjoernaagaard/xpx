use std::path::Path;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn verify(rule: &str, source: &str, lines: &[usize]) -> String {
    let rules = RuleSet::from_selectors(&[format!("mapie/{rule}")], &[]).expect("MAPIE rule");
    let check = |src: &str| xpx::check_source(src, Path::new("example.py"), &rules);
    let result = check(source);
    assert!(result.syntax_error.is_none());
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        lines
    );
    let (fixed, _) = apply_fixes(source, &result.diagnostics, true);
    assert!(check(&fixed).syntax_error.is_none(), "{fixed}");
    fixed
}

#[test]
fn aci_requires_adaptation_on_the_same_model() {
    let fixed = verify(
        "aci-without-infinite-bounds",
        r#"from mapie.regression import TimeSeriesRegressor as Series
model = Series(method="aci")
model.predict(X_step, allow_infinite_bounds=False)
model.predict(X_step, **options)
model.adapt_conformal_inference(X_step, y_step)
other = Series(method="aci")
other.predict(X_step)
"#,
        &[3],
    );
    assert!(fixed.contains("model.predict(X_step, allow_infinite_bounds=True)"));
}
