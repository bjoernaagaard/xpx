use std::path::Path;
use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("category_encoders/{rule}")], &[]).unwrap();
    let result = xpx::check_source(source, Path::new("example.py"), &rules);
    assert!(result.syntax_error.is_none(), "{:?}", result.syntax_error);
    result.diagnostics
}

#[test]
fn columns_inside_transformers() {
    let source = r#"import category_encoders as ce
columns = make_column_transformer((ce.BinaryEncoder(), ["zip_code"]), remainder="passthrough")
make_column_transformer((ce.BinaryEncoder(0, verbose=True,), ["x"]))
make_column_transformer((ce.BinaryEncoder( # keep
), ["x"]))
make_column_transformer((ce.OrdinalEncoder(), ["x"]))
make_column_transformer((ce.BinaryEncoder(0, cols), ["x"]))
make_column_transformer((ce.BinaryEncoder(**opts), ["x"]))
def shadow(ce):
    make_column_transformer((ce.BinaryEncoder(), ["x"]))
"#;
    let diagnostics = check("cols-left-to-dtype", source);
    assert_eq!(diagnostics.len(), 4);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains(r#"ce.BinaryEncoder(cols="all")"#));
    assert!(fixed.contains(r#"ce.BinaryEncoder(0, verbose=True, cols="all",)"#));
    assert_eq!(check("cols-left-to-dtype", &fixed).len(), 2);
}
