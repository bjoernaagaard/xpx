use std::path::Path;

use xpx::registry::RuleSet;

fn lightgbm_rules(id: &str) -> RuleSet {
    RuleSet::from_selectors(&[id.to_string()], &[]).expect("valid lightgbm rule selector")
}

#[test]
fn lightgbm_early_stop_on_test_covers_eval_set_and_metrics() {
    let source = "\
import lightgbm as lgb
from sklearn.metrics import accuracy_score
from sklearn.model_selection import train_test_split

def bad_eval_set(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y)
    model = lgb.LGBMClassifier()
    model.fit(X_train, y_train, eval_set=[(X_test, y_test)], callbacks=[lgb.early_stopping(5)])
    preds = model.predict(X_test)
    return accuracy_score(y_test, preds)

def good_refit_before_score(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y)
    model = lgb.LGBMClassifier()
    model.fit(X_train, y_train, eval_X=X_test, eval_y=y_test, callbacks=[lgb.early_stopping(5)])
    model.fit(X_train, y_train)
    return model.score(X_test, y_test)
";
    let rule_set = lightgbm_rules("lightgbm/early-stop-on-test");
    let res = xpx::check_source(source, Path::new("lgb_es.py"), &rule_set);
    assert!(res.syntax_error.is_none());
    let lines: Vec<usize> = res
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![8]);
}
