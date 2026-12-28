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
    let (safe_fixed, safe_count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(safe_count, 0);
    assert_eq!(safe_fixed, source);
    let (all_fixed, all_count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(all_count, 2);
    assert!(all_fixed.contains(r#"ce.HashingEncoder(cols=["city"], n_components=64)"#));
    assert!(all_fixed.contains("encoder.get_feature_names_out()"));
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

#[test]
fn encoder_noise_respects_seeds_and_explicit_cv() {
    let rule = "encoder-noise-without-seed";
    let source = r#"import category_encoders as ce
from category_encoders.wrapper import NestedCVWrapper as Wrapper
encoder = ce.LeaveOneOutEncoder(cols=["city"], sigma=0.05)
ce.GLMMEncoder(randomized=True)
Wrapper(encoder, 4)
Wrapper(encoder, 4, False)
Wrapper(encoder, cv=splitter)
ce.WOEEncoder(1,2,3,4,5,6,7,randomized=True)
ce.CatBoostEncoder(sigma=0.0)
ce.CatBoostEncoder(sigma=0)
ce.CatBoostEncoder(sigma=s, **opts)
"#;
    let (fixed, count) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(count, 3);
    assert!(fixed.contains(r#"ce.LeaveOneOutEncoder(cols=["city"], sigma=0.05, random_state=0)"#));
    assert!(check(rule, &fixed).is_empty());
    assert!(check(rule, &format!("np.random.seed(0)\n{source}")).is_empty());
}

#[test]
fn hashing_respects_positional_width_and_special_uses() {
    let rule = "hashing-default-components";
    let source = r#"from category_encoders.hashing import HashingEncoder as H
encoder = H(cols=["city", "shop"])
H(1,2,3,4)
H(*args)
H(**kwargs)
isinstance(H(), Base)
H().hashing_trick(X, N=64)
"#;
    let (fixed, count) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"H(cols=["city", "shop"], n_components=1024)"#));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn handle_options_follow_each_encoder_contract() {
    let rule = "invalid-handle-option";
    let source = r#"import category_encoders as ce
encoder = ce.OneHotEncoder(cols=["city"], handle_unknown="ignore")
ce.MultiHotEncoder(handle_missing="ignore", handle_unknown="indicator")
ce.MultiHotEncoder(handle_missing="bad", handle_unknown="ignore")
ce.RankHotEncoder(handle_missing="ignore", handle_unknown="indicator")
ce.CountEncoder(handle_missing="other")
ce.BinaryEncoder(handle_missing="indicator")
ce.TargetEncoder(handle_unknown=f"{option}")
ce.HashingEncoder(handle_missing=None, handle_unknown=flag, n_components=4)
ce.HashingEncoder(handle_unknown=1, handle_missing=2,)
with pytest.raises(TypeError):
    ce.HashingEncoder(handle_missing=1)
with self.assertRaises(ValueError):
    ce.OrdinalEncoder(handle_unknown="ignore")
try:
    ce.WOEEncoder(handle_missing="indicator")
except ValueError:
    pass
"#;
    let (fixed, count) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(count, 5);
    assert!(fixed.contains(r#"ce.OneHotEncoder(cols=["city"], handle_unknown="value")"#));
    assert!(
        fixed.contains(r#"ce.MultiHotEncoder(handle_missing="value", handle_unknown="value")"#)
    );
    assert!(fixed.contains("ce.HashingEncoder(n_components=4)"));
    assert!(fixed.contains("ce.HashingEncoder()"));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn preserve_names_in_both_pipeline_forms() {
    let rule = "named-cols-after-array-step";
    let source = r#"import category_encoders as ce
from sklearn.pipeline import Pipeline as P
model = make_pipeline(SimpleImputer(strategy="most_frequent"), ce.OneHotEncoder(cols=["city"]))
P([("scale", StandardScaler()), ("encode", ce.BinaryEncoder(cols=["city"]))])
make_pipeline(SimpleImputer(), ce.BinaryEncoder(cols=[0]))
make_pipeline(ce.BinaryEncoder(cols=["city"]), StandardScaler())
"#;
    let (fixed, count) = apply_fixes(source, &check(rule, source), true);
    assert_eq!(count, 2);
    assert!(
        fixed.contains(r#"SimpleImputer(strategy="most_frequent").set_output(transform="pandas")"#)
    );
    assert!(fixed.contains(r#"StandardScaler().set_output(transform="pandas")"#));
    assert!(check(rule, &fixed).is_empty());
    assert!(
        check(
            rule,
            &format!("{source}set_config(transform_output='pandas')")
        )
        .is_empty()
    );
}

#[test]
fn only_count_none_has_a_pipeline_fix() {
    let source = r#"import category_encoders as ce
model = make_pipeline(ce.OneHotEncoder(cols=["city"], handle_unknown="return_nan"), LogisticRegression())
Pipeline([("count", ce.CountEncoder(handle_unknown=None)), ("model", LogisticRegression())])
make_pipeline(ce.BinaryEncoder(handle_missing="return_nan"), CatBoostRegressor())
make_pipeline(ce.CountEncoder(handle_unknown=None), XGBClassifier())
make_pipeline(ce.CountEncoder(handle_unknown=None), SimpleImputer())
"#;
    let rule = "nan-into-pipeline";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"ce.CountEncoder(handle_unknown="value")"#));
    assert_eq!(check(rule, &fixed).len(), 1);
}

#[test]
fn ordinal_pairs_preserve_categories_and_codes() {
    let source = r#"import category_encoders as ce
mapping = [{"col": "size", "mapping": [("small", 1), ("medium", 2), ("large", 3)]}]
encoder = ce.OrdinalEncoder(cols=["size"], mapping=mapping)
other = {"mapping": [("k", 1)]}
mixed = {"col":"a", "mapping":[("k",1), *rest]}
malformed = {"col":"a", "mapping":[("k",1), (2,)]}
"#;
    let rule = "ordinal-mapping-pairs";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 2);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#""mapping": {"small": 1, "medium": 2, "large": 3}"#));
    assert_eq!(check(rule, &fixed).len(), 1);
}

#[test]
fn ordinal_unknown_policy_preserves_manual_arguments() {
    let source = r#"import category_encoders as ce
encoder = ce.OrdinalEncoder(cols=["size"], mapping=[{"col": "size", "mapping": {"small": 1, "medium": 2}}])
ce.OrdinalEncoder(mapping=None)
ce.OrdinalEncoder(mapping=codes, **options)
ce.OrdinalEncoder(*args, mapping=codes)
ce.OrdinalEncoder(mapping=codes, # custom
)
ce.OrdinalEncoder(mapping=codes, \
    verbose=1)
"#;
    let rule = "ordinal-mapping-unknown";
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 4);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains(r#"}], handle_unknown="error")"#));
    assert_eq!(check(rule, &fixed).len(), 3);
}

#[test]
fn removed_options_and_array_methods() {
    let rule = "removed-in-category-encoders";
    let source = r#"import category_encoders as ce
encoder = ce.OneHotEncoder(impute_missing=True)
ce.OrdinalEncoder(impute_missing=False)
ce.OneHotEncoder(impute_missing=True, handle_missing="value")
ce.LeaveOneOutEncoder(randomized=False)
ce.LeaveOneOutEncoder(randomized=True)
ce.LeaveOneOutEncoder(randomized=True, sigma=0.1)
encoder.feature_names_out_.count("a")
encoder.feature_names_out_.append("b")
encoder.get_feature_names_out().index("a")
encoder.get_feature_names_out().pop()
def shadow(list):
    return encoder.feature_names_out_.count("a")
"#;
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 11);
    let (safe, count) = apply_fixes(source, &diagnostics, false);
    assert_eq!(count, 2);
    assert!(safe.contains("list(encoder.feature_names_out_).count"));
    assert!(safe.contains("list(encoder.get_feature_names_out()).index"));
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 5);
    assert!(fixed.contains(r#"ce.OneHotEncoder(handle_missing="value")"#));
    assert!(fixed.contains("ce.LeaveOneOutEncoder(sigma=0.1)"));
    assert_eq!(check(rule, &fixed).len(), 6);
}

#[test]
fn contrast_columns_and_renamed_helpers() {
    let rule = "removed-in-category-encoders";
    let source = r#"import category_encoders as ce
from category_encoders.utils import get_obj_cols as old
from category_encoders import utils as u
cols = old(X)
mixin = u.TransformerWithTargetMixin
df = ce.SumEncoder().fit_transform(X)
del df["intercept"]
df.pop('intercept')
df.drop(columns=['intercept'], errors="ignore")
other.insert(0, "intercept", values)
other.drop(columns=["intercept"])
with pytest.raises(KeyError):
    df.pop("intercept")
"#;
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 4);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2);
    assert!(fixed.contains("import get_categorical_cols as old"));
    assert!(fixed.contains("u.SupervisedTransformerMixin"));
    assert!(check(rule, &format!("{fixed}df.assign(intercept=1)")).is_empty());
}

#[test]
fn sklearn_replacements_choose_columns_and_manage_imports() {
    let rule = "sklearn-ships-encoder";
    let source = r#"import category_encoders as ce
encoder = ce.OneHotEncoder(cols=["city", "shop"])
X_encoded = encoder.fit_transform(X)
ce.OrdinalEncoder(cols="all")
ce.TargetEncoder(return_df=True)
ce.TargetEncoder(smoothing=5)
ce.OrdinalEncoder(use_cat_names=True)
ce.OneHotEncoder(**kwargs)
ce.wrapper.NestedCVWrapper(ce.TargetEncoder())
make_column_transformer((ce.OneHotEncoder(), ["city"]))
"#;
    let diagnostics = check(rule, source);
    assert_eq!(diagnostics.len(), 3);
    for (diagnostic,expected) in diagnostics.iter().zip([
        r#"make_column_transformer((sklearn.preprocessing.OneHotEncoder(handle_unknown="ignore", sparse_output=False), ["city", "shop"]), remainder="passthrough")"#,
        r#"sklearn.preprocessing.OrdinalEncoder(handle_unknown="use_encoded_value", unknown_value=-1)"#,
        "sklearn.preprocessing.TargetEncoder()",
    ]) {
        let (fixed,count) = apply_fixes(source,std::slice::from_ref(diagnostic),true);
        assert_eq!(count,1);
        assert!(fixed.contains(expected));
        assert!(fixed.contains("import sklearn.preprocessing"));
        assert_eq!(check(rule,&fixed).len(),2);
    }
    let source = "import category_encoders as ce\ndef f(sklearn): return ce.TargetEncoder()";
    assert!(check(rule, source)[0].fix.is_none());
}

#[test]
fn supervised_encoder_requires_target() {
    let rule = "supervised-encoder-without-target";
    let source = r#"import category_encoders as ce
from sklearn.preprocessing import TargetEncoder as SkTarget

X_encoded = ce.TargetEncoder(cols=["city"]).fit_transform(X)
ce.CatBoostEncoder(cols=["city"]).fit(X)
enc = ce.JamesSteinEncoder(cols=["city"])
enc.fit_transform(X)
rebound = ce.WOEEncoder()
rebound = ce.OrdinalEncoder()
rebound.fit(X)
ce.OrdinalEncoder().fit(X)
SkTarget().fit(X)
ce.TargetEncoder().fit(X, y)
ce.WOEEncoder().fit(*args)
ce.WOEEncoder().fit(X=X)
try:
    ce.CatBoostEncoder().fit(X)
except ValueError:
    pass
with pytest.raises(TypeError):
    ce.TargetEncoder().fit_transform(X)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 3);
    assert!(diags.iter().all(|d| d.fix.is_none()));
}

#[test]
fn transform_with_test_target_distinguishes_severities() {
    use xpx::registry::Severity;
    let rule = "transform-with-test-target";
    let source = r#"import category_encoders as ce
from category_encoders.wrapper import PolynomialWrapper

loo = ce.LeaveOneOutEncoder(cols=["city"])
loo.fit(X_train, y_train)
a = loo.transform(X_test, y_test)
b = loo.transform(X_val, y=y_val)
woe = ce.WOEEncoder(cols=["city"]).fit(X_train, y_train)
c = woe.transform(df_valid, y_valid)
poly = PolynomialWrapper(ce.TargetEncoder())
d = poly.transform(holdout_x, holdout_y)
ok1 = loo.transform(X_train, y_train)
ok2 = loo.transform(X_test, None)
ok3 = loo.transform(X_test, True)
ok4 = loo.transform(my_val, y_val)
ord_enc = ce.OrdinalEncoder().fit(X_train)
ok5 = ord_enc.transform(X_test, y_test)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 4);
    assert_eq!(diags[0].severity, Severity::Error);
    assert_eq!(diags[1].severity, Severity::Error);
    assert_eq!(diags[2].severity, Severity::Warning);
    assert_eq!(diags[3].severity, Severity::Warning);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains("a = loo.transform(X_test)"));
    assert!(fixed.contains("b = loo.transform(X_val)"));
    assert!(fixed.contains("c = woe.transform(df_valid)"));
    assert!(fixed.contains("d = poly.transform(holdout_x)"));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn wrapper_fit_returns_none_variants() {
    let rule = "wrapper-fit-returns-none";
    let source = r#"import category_encoders as ce
from category_encoders.wrapper import NestedCVWrapper, PolynomialWrapper

a = PolynomialWrapper(ce.TargetEncoder(cols=["city"])).fit(X, y).transform(X)
b = PolynomialWrapper(ce.TargetEncoder()).fit(X, y).transform(X_test)
c = NestedCVWrapper(ce.TargetEncoder(), cv=2, random_state=0).fit(X, y)
wrapper = PolynomialWrapper(ce.TargetEncoder())
d = wrapper.fit(X, y)
e = wrapper.fit(X, y).transform(X)
wrapper.fit(X, y)
ok = wrapper.fit_transform(X, y)
with pytest.raises(AttributeError):
    PolynomialWrapper(ce.TargetEncoder()).fit(X, y).transform(X)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 5);
    assert!(diags[0].fix.is_some());
    assert!(diags[1..].iter().all(|d| d.fix.is_none()));
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(
        fixed.contains(
            r#"a = PolynomialWrapper(ce.TargetEncoder(cols=["city"])).fit_transform(X, y)"#
        )
    );
    assert_eq!(check(rule, &fixed).len(), 4);
}

#[test]
fn zero_regularization_and_smoothing() {
    let rule = "zero-regularization";
    let source = r#"import category_encoders as ce

a = ce.WOEEncoder(cols=["city"], regularization=0)
b = ce.WOEEncoder(regularization=0.0)
c = ce.CountTargetEncoder(cols=["city"], smoothing=0)
d = ce.CountTargetEncoder(smoothing=0.00)
ok1 = ce.WOEEncoder(regularization=0.5)
ok2 = ce.CountTargetEncoder(smoothing=0.5)
ok3 = ce.TargetEncoder(smoothing=0)
try:
    ce.WOEEncoder(regularization=0)
except ValueError:
    pass
with pytest.raises(ValueError):
    ce.CountTargetEncoder(smoothing=0)
"#;
    let diags = check(rule, source);
    assert_eq!(diags.len(), 4);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 4);
    assert!(fixed.contains(r#"a = ce.WOEEncoder(cols=["city"], regularization=1.0)"#));
    assert!(fixed.contains("b = ce.WOEEncoder(regularization=1.0)"));
    assert!(fixed.contains(r#"c = ce.CountTargetEncoder(cols=["city"], smoothing=1.0)"#));
    assert!(fixed.contains("d = ce.CountTargetEncoder(smoothing=1.0)"));
    assert!(check(rule, &fixed).is_empty());
}

#[test]
fn audit4b_wrapper_fit_withholds_fix_on_parenthesized_receiver() {
    let source = "import category_encoders as ce
from category_encoders.wrapper import PolynomialWrapper

a = (PolynomialWrapper(ce.TargetEncoder()).fit(X, y)).transform(X)
";
    let diags = check("wrapper-fit-returns-none", source);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());
}
