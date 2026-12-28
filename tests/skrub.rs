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

#[test]
fn joiner_conflicting_keys() {
    let source = r#"import skrub
from skrub import InterpolationJoiner as IJ
joined = skrub.fuzzy_join(left, right, on="city", left_on="city_name")
IJ(key=k, aux_key=r)
skrub.MultiAggJoiner(tables, keys=cols, aux_keys=right)
skrub.Joiner(other, key=None, main_key=k)
skrub.AggJoiner(other, key=k, main_key=None)
skrub.fuzzy_join(left, right, left_on="city_name", right_on="city")
"#;
    let fixed = source
        .replace(", on=\"city\"", "")
        .replace("IJ(key=k, ", "IJ(")
        .replace(", keys=cols", "");
    check("skrub/joiner-conflicting-keys", source, &[3, 4, 5], &fixed);
}

#[test]
fn minhash_murmur_with_minmax() {
    let source = r#"from skrub import MinHashEncoder
enc = MinHashEncoder(n_components=30, hashing="murmur", minmax_hash=True)
MinHashEncoder(minmax_hash=True, hashing='murmur')
MinHashEncoder(hashing="murmur", minmax_hash=1)
MinHashEncoder(hashing='murmur')
"#;
    let fixed = source
        .replace("\"murmur\", minmax_hash=True", "\"fast\", minmax_hash=True")
        .replace("True, hashing='murmur'", "True, hashing=\"fast\"");
    check("skrub/minhash-murmur-with-minmax", source, &[2, 3], &fixed);
}

#[test]
fn minhash_odd_components_minmax() {
    let source = r"from skrub import MinHashEncoder
enc = MinHashEncoder(n_components=31, minmax_hash=True)
MinHashEncoder(n_components=18446744073709551615, minmax_hash=True)
MinHashEncoder(n_components=0x1f, minmax_hash=True)
MinHashEncoder(n_components=3_1, minmax_hash=True)
MinHashEncoder(n_components=3, minmax_hash=flag)
";
    let fixed = source
        .replace("=31,", "=32,")
        .replace("=18446744073709551615,", "=18446744073709551616,");
    check(
        "skrub/minhash-odd-components-minmax",
        source,
        &[2, 3],
        &fixed,
    );
}

#[test]
fn string_encoder_hashing_vocabulary() {
    let source = r#"from skrub import StringEncoder
enc = StringEncoder(vectorizer="hashing", vocabulary=["abc", "def"])
StringEncoder(vocabulary=words, vectorizer='hashing')
StringEncoder(vectorizer="hashing", vocabulary=None)
StringEncoder(vectorizer=method, vocabulary=words)
"#;
    let fixed = source
        .replace("\"hashing\", vocabulary=[", "\"tfidf\", vocabulary=[")
        .replace("'hashing'", "\"tfidf\"");
    check(
        "skrub/string-encoder-hashing-vocabulary",
        source,
        &[2, 3],
        &fixed,
    );
}

#[test]
fn unfitted_keep_subsampling() {
    let source = r"import skrub
learner = pred.skb.make_learner(keep_subsampling=True)
pred.skb.make_grid_search(fitted=False, keep_subsampling=True)
pred.skb.make_randomized_search(keep_subsampling=True, **options)
pred.skb.make_grid_search(fitted=flag, keep_subsampling=True)
learner = pred.skb.make_learner(fitted=True, keep_subsampling=True)
make_learner(keep_subsampling=True)
";
    let fixed = source
        .replace(
            "skb.make_learner(keep_subsampling=True)",
            "skb.make_learner(keep_subsampling=False)",
        )
        .replace(
            "fitted=False, keep_subsampling=True",
            "fitted=False, keep_subsampling=False",
        );
    check("skrub/unfitted-keep-subsampling", source, &[2, 3], &fixed);
}

#[test]
fn audit9c_skrub_zero_literals_and_nonliteral_negation() {
    let source = "import skrub
skrub.choose_float(0., 1.0, log=True)
skrub.choose_float(.0, 1.0, log=True)
skrub.choose_float(0.0_0, 1.0, log=True)
skrub.choose_int(0_0, 10, log=True)
skrub.choose_int(0x0, 10, log=True)
skrub.choose_float(1e-500, 1.0, log=True)
";
    let fixed = source
        .replace("(0.,", "(1e-4,")
        .replace("(.0,", "(1e-4,")
        .replace("(0.0_0,", "(1e-4,")
        .replace("(0_0,", "(1,")
        .replace("(0x0,", "(1,");
    check(
        "skrub/choose-log-nonpositive-low",
        source,
        &[2, 3, 4, 5, 6],
        &fixed,
    );
    let nonliteral = "import skrub\nskrub.choose_float(-delta, 1.0, log=True)\n";
    let rules =
        RuleSet::from_selectors(&["skrub/choose-log-nonpositive-low".to_string()], &[]).unwrap();
    let result = xpx::check_source(nonliteral, Path::new("example.py"), &rules);
    assert_eq!(result.diagnostics.len(), 1);
    assert!(result.diagnostics[0].fix.is_none());
}
