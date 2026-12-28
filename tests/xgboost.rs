use std::path::Path;

use xpx::registry::RuleSet;

fn xgboost_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid xgboost rule selector")
}

#[test]
fn xgboost_early_stop_on_test_covers_callback_and_metrics() {
    let source = "\
from sklearn.metrics import roc_auc_score
from sklearn.model_selection import train_test_split
from xgboost import XGBClassifier
from xgboost.callback import EarlyStopping

def bad_callback(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y)
    stop = EarlyStopping(rounds=5)
    model = XGBClassifier(callbacks=[stop])
    model.fit(X_train, y_train, eval_set=[(X_test, y_test)])
    return roc_auc_score(y_test, model.predict_proba(X_test))

def good_separate_val(X, y):
    X_dev, X_test, y_dev, y_test = train_test_split(X, y)
    X_train, X_val, y_train, y_val = train_test_split(X_dev, y_dev)
    model = XGBClassifier(early_stopping_rounds=5)
    model.fit(X_train, y_train, eval_set=[(X_val, y_val)])
    return model.score(X_test, y_test)
";
    let rule_set = xgboost_rules("xgboost/early-stop-on-test");
    let res = xpx::check_source(source, Path::new("xgb_es.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![10]);
}
