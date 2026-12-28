use std::path::Path;
use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn check(id: &str, source: &str, expected: &[usize], fixed: &str) {
    let rules = RuleSet::from_selectors(&[id.to_owned()], &[]).expect("valid rule");
    let path = Path::new("example.py");
    let result = xpx::check_source(source, path, &rules);
    assert!(result.syntax_error.is_none());
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        expected
    );
    let (actual, _) = apply_fixes(source, &result.diagnostics, true);
    assert_eq!(actual, fixed);
    let after = xpx::check_source(fixed, path, &rules);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn choose_log_nonpositive_low() {
    let source = r#"import skrub
from skrub import choose_int as integer
lr = skrub.choose_float(0.0, 1.0, log=True, name="lr")
integer(low=-2, high=8, log=True)
skrub.choose_float(0e-5, 1, log=True)
integer(0, 10, log=False)
skrub.choose_float(1e-500, 1, log=True)
unrelated.choose_int(0, 2, log=True)
def shadow(integer):
    integer(0, 1, log=True)
"#;
    let fixed = source
        .replace("(0.0,", "(1e-4,")
        .replace("low=-2", "low=1")
        .replace("(0e-5,", "(1e-4,");
    check(
        "skrub/choose-log-nonpositive-low",
        source,
        &[3, 4, 5],
        &fixed,
    );
}
