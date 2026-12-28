use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{argument_text, is_pipeline, model_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/decay-without-sample-weight",
    name: "decay-without-sample-weight",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "`DecayEstimator` requires a model whose `fit` accepts `sample_weight`.",
};

const UNWEIGHTED: &[&str] = &[
    "ARDRegression",
    "CCA",
    "GaussianProcessClassifier",
    "GaussianProcessRegressor",
    "GroupedClassifier",
    "GroupedPredictor",
    "GroupedRegressor",
    "HierarchicalClassifier",
    "HierarchicalPredictor",
    "HierarchicalRegressor",
    "KNeighborsClassifier",
    "KNeighborsRegressor",
    "LabelPropagation",
    "LabelSpreading",
    "Lars",
    "LassoLars",
    "LassoLarsIC",
    "LinearDiscriminantAnalysis",
    "NearestCentroid",
    "OrthogonalMatchingPursuit",
    "PassiveAggressiveClassifier",
    "PassiveAggressiveRegressor",
    "PLSCanonical",
    "PLSRegression",
    "QuadraticDiscriminantAnalysis",
    "RadiusNeighborsClassifier",
    "RadiusNeighborsRegressor",
    "TheilSenRegressor",
];

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Call(inner)) = call.arguments.find_argument_value("model", 0) else {
        return;
    };
    let Some(model) = model_name(checker, inner) else {
        return;
    };
    if is_pipeline(model) {
        let fix = move_inside(checker, call, inner, model);
        let message = "DecayEstimator passes sample_weight to the model's fit, and a Pipeline raises ValueError \"Pipeline.fit does not accept the sample_weight parameter\". Put the DecayEstimator around the last step, inside the pipeline.";
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    } else if UNWEIGHTED.contains(&model) {
        let message = format!(
            "DecayEstimator passes sample_weight to the model's fit, which {model} does not take, so fit raises TypeError \"does not have 'sample_weight'\". Use a model that takes sample_weight."
        );
        checker.report(&RULE, call.range(), message);
    }
}

fn move_inside(
    checker: &Checker<'_>,
    outer: &ExprCall,
    inner: &ExprCall,
    model: &str,
) -> Option<Fix> {
    let [first, last] = inner.arguments.args.as_ref() else {
        return None;
    };
    if !matches!(model, "make_pipeline" | "make_debug_pipeline")
        || outer.arguments.args.len() != 1
        || !outer.arguments.keywords.is_empty()
        || !inner.arguments.keywords.is_empty()
        || first.is_starred_expr()
        || last.is_starred_expr()
        || checker.indexer().comment_ranges().intersects(outer.range())
    {
        return None;
    }
    let replacement = format!(
        "{}({}, {}({}))",
        checker.slice(&*inner.func),
        argument_text(checker, first),
        checker.slice(&*outer.func),
        argument_text(checker, last)
    );
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        outer.range(),
    )))
}
