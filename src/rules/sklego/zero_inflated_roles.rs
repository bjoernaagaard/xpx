use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::model_name;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/zero-inflated-roles",
    name: "zero-inflated-roles",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "ZeroInflatedRegressor expects a classifier first and a regressor second.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let wrong_first = args
        .find_argument_value("classifier", 0)
        .and_then(|value| estimator_name(checker, value))
        .filter(|name| is_regressor(name));
    let wrong_second = args
        .find_argument_value("regressor", 1)
        .and_then(|value| estimator_name(checker, value))
        .filter(|name| is_classifier(name));
    if let (Some(name), Some(_)) = (wrong_first, wrong_second)
        && let [regressor, classifier] = args.args.as_ref()
        && args.keywords.is_empty()
        && !checker.indexer().comment_ranges().intersects(args.range())
    {
        let replacement = format!(
            "(classifier={}, regressor={})",
            checker.slice(classifier),
            checker.slice(regressor)
        );
        let message = format!(
            "ZeroInflatedRegressor takes the classifier first and the regressor second, and fit raises ValueError \"`classifier` has to be a classifier\" on {name}. Pass classifier= and regressor= in the right roles."
        );
        checker.report_with_fix(
            &RULE,
            call.range(),
            message,
            Fix::unsafe_edit(Edit::range_replacement(replacement, args.range())),
        );
        return;
    }
    for (role, wrong) in [("classifier", wrong_first), ("regressor", wrong_second)] {
        if let Some(name) = wrong {
            let message = format!(
                "ZeroInflatedRegressor takes the classifier first and the regressor second, and fit raises ValueError \"`{role}` has to be a {role}\" on {name}. Pass a {role} there."
            );
            checker.report(&RULE, call.range(), message);
        }
    }
}

// The role patterns also cover user-defined estimators and third-party libraries.
fn estimator_name<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    let call = expr.as_call_expr()?;
    model_name(checker, call).or_else(|| match call.func.as_ref() {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    })
}

fn is_regressor(name: &str) -> bool {
    name.ends_with("Regressor")
        || name.ends_with("Ridge")
        || name.ends_with("RidgeCV")
        || matches!(
            name,
            "LinearRegression"
                | "Lasso"
                | "LassoCV"
                | "ElasticNet"
                | "ElasticNetCV"
                | "SVR"
                | "NuSVR"
                | "LinearSVR"
        )
}

fn is_classifier(name: &str) -> bool {
    name.ends_with("Classifier")
        || (name.len() > 2 && name.ends_with("NB"))
        || matches!(
            name,
            "LogisticRegression" | "LogisticRegressionCV" | "SVC" | "NuSVC" | "LinearSVC"
        )
}
