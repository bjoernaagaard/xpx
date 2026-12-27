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

#[test]
fn deprecated_features_have_different_safety() {
    let source = r#"import category_encoders as ce
encoder = ce.BinaryEncoder().fit(X)
names = encoder.get_feature_names()
hasher = ce.HashingEncoder(cols=["city"], max_sample=1000, n_components=64)
ce.HashingEncoder(max_sample=10, **opts)
"#;
    let rule = "deprecated-in-category-encoders";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"ce.HashingEncoder(cols=["city"], n_components=64)"#));
    assert!(
        apply_fixes(source, &diagnostics, true)
            .0
            .contains("encoder.get_feature_names_out()")
    );
    for prefix in ["import sklearn as sk", "def get_feature_names(): pass"] {
        assert_eq!(check(rule, &format!("{prefix}\n{source}")).len(), 1);
    }
}

#[test]
fn encode_only_training_rows() {
    let source = r#"from category_encoders import TargetEncoder

X_encoded = TargetEncoder(cols=["city"]).fit_transform(X, y)
X_train, X_test, y_train, y_test = train_test_split(X_encoded, y, random_state=0)
"#;
    let rule = "encode-before-split";
    let (fixed, count) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(count, 1);
    assert_eq!(
        fixed,
        r#"from category_encoders import TargetEncoder

X_train, X_test, y_train, y_test = train_test_split(X, y, random_state=0)
encoder = TargetEncoder(cols=["city"])
X_train = encoder.fit_transform(X_train, y_train)
X_test = encoder.transform(X_test)
"#
    );
    let source = "from category_encoders import TargetEncoder
X[col] = TargetEncoder().fit_transform(X[col], y)
train_test_split(X, y)
labels_x = TargetEncoder().fit_transform(X, y)
train_test_split(labels_x, y)
cross_validate(model, TargetEncoder().fit_transform(X,y), y)
";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("cross_validate(make_pipeline(TargetEncoder(), model), X, y)"));
    assert_eq!(check(rule, &fixed).len(), 1);
}
