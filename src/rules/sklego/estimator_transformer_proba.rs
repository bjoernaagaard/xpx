use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/estimator-transformer-proba",
    name: "estimator-transformer-proba",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "`EstimatorTransformer` flattens class probabilities into a single column.",
};

const MESSAGE: &str = "EstimatorTransformer reshapes the output to one column, so predict_proba on 400 rows came back with the shape (800, 1), and a pipeline around it raised ValueError. Use predict_func=\"decision_function\" for a binary model, or scikit-learn's StackingClassifier(stack_method=\"predict_proba\").";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(Expr::StringLiteral(func)) = call.arguments.find_argument_value("predict_func", 1)
        && matches!(func.value.to_str(), "predict_proba" | "predict_log_proba")
    {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
