use std::path::Path;
use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("optbinning/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn binning_before_split_variants_and_fix() {
    let rule = "binning-before-split";
    let source = r#"from optbinning import OptimalBinning
from sklearn.model_selection import train_test_split

optb = OptimalBinning(monotonic_trend="ascending").fit(x, y)
x_train, x_test, y_train, y_test = train_test_split(x, y, test_size=0.2, random_state=0)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 1);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        r#"from optbinning import OptimalBinning
from sklearn.model_selection import train_test_split

x_train, x_test, y_train, y_test = train_test_split(x, y, test_size=0.2, random_state=0)
optb = OptimalBinning(monotonic_trend="ascending").fit(x_train, y_train)
"#
    );
    assert!(check(rule, &fixed).is_empty());

    let test_rows = "import optbinning as ob
b = ob.OptimalBinning()
b.fit(x_test, y_test)
b.fit_transform(holdout, y_holdout)
b.fit(x_train, y_train)
b.fit(x_val, y_val)
b.fit(x_test, None)
";
    let diags = check(rule, test_rows);
    assert_eq!(diags.len(), 2);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}
