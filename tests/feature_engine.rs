use std::path::Path;

use xpx::diagnostic::Diagnostic;
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("feature_engine/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("pipeline.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn arbitrary_outlier_capper_empty_checks_positional_and_keyword_dicts() {
    let source = r#"from feature_engine.outliers import ArbitraryOutlierCapper

a = ArbitraryOutlierCapper()
b = ArbitraryOutlierCapper(max_capping_dict=None, min_capping_dict={})
c = ArbitraryOutlierCapper(None, {})
d = ArbitraryOutlierCapper(missing_values="ignore")
ok1 = ArbitraryOutlierCapper(max_capping_dict={"age": 100})
ok2 = ArbitraryOutlierCapper(None, {"age": 0})
ok3 = ArbitraryOutlierCapper({"age": 100})
ok4 = ArbitraryOutlierCapper(max_capping_dict=bounds)
ok5 = ArbitraryOutlierCapper(**kwargs)
ok6 = ArbitraryOutlierCapper(*args)
"#;
    let diags = check("arbitrary-outlier-capper-empty", source);
    assert_eq!(diags.len(), 4);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}
