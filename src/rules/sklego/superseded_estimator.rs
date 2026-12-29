use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{import_edit_fits, needs_import};
use crate::checker::Checker;
use crate::edits::ensure_from_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/superseded-estimator",
    name: "superseded-estimator",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use the recommended replacements for superseded scikit-lego estimators.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let message = match name {
        "QuantileRegression" | "LADRegression" => format!(
            "{name} warns on scikit-lego 0.9.8 and later and asks for scikit-learn's QuantileRegressor. Use sklearn.linear_model.QuantileRegressor, which takes quantile= and alpha= and solves the same loss with a linear program."
        ),
        "RepeatingBasisFunction" => "RepeatingBasisFunction warns on scikit-lego 0.9.8 and later and asks for scikit-learn's SplineTransformer. Use SplineTransformer(extrapolation=\"periodic\") on the column, inside a ColumnTransformer.".into(),
        "DemographicParityClassifier" | "EqualOpportunityClassifier" => format!(
            "{name} warns on scikit-lego 0.9.8 and later and asks for fairlearn's ThresholdOptimizer around a scikit-learn LogisticRegression. Use ThresholdOptimizer with the constraint the warning names."
        ),
        "IdentityTransformer" if call.arguments.is_empty() => {
            let message = "IdentityTransformer() returns its input, which scikit-learn's FunctionTransformer() also does. Both returned the same array. Write FunctionTransformer(). In a ColumnTransformer or FeatureUnion, \"passthrough\" also works.";
            let fix = replace_identity(checker, call);
            checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
            return;
        }
        _ => return,
    };
    checker.report(RULE.since("0.9.8"), call.range(), message);
}

fn replace_identity(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    const MODULE: &str = "sklearn.preprocessing";
    const NAME: &str = "FunctionTransformer";
    if checker
        .indexer()
        .comment_ranges()
        .intersects(call.func.range())
    {
        return None;
    }
    let import = if needs_import(checker, call.start(), MODULE, NAME)? {
        let edit = ensure_from_import(checker, MODULE, NAME);
        if let Some(ref e) = edit
            && !import_edit_fits(checker, checker.semantic().scope_id, call.start(), e)
        {
            return None;
        }
        edit
    } else {
        None
    };
    Some(Fix::unsafe_edits(
        Edit::range_replacement(NAME.into(), call.func.range()),
        import,
    ))
}
